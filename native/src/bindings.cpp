// Python ownership ends at decode(). The render loop holds no borrowed buffers.
#include "vela3d/render.hpp"
#include "vela3d/workers.hpp"

#include <memory>
#include "vela3d/geometry.hpp"
#include "vela3d/model.hpp"
#include "vela3d/paths.hpp"

#include <pybind11/pybind11.h>
#include <pybind11/stl.h>

#include <algorithm>
#include <chrono>
#include <cmath>
#include <limits>
#include <numbers>
#include <string_view>
#include <unordered_map>

namespace py = pybind11;
using namespace py::literals;
using namespace vela3d;
namespace {
using Clock = std::chrono::steady_clock;

py::dict build_info() {
    return py::dict("backend"_a="cpp", "version"_a=VELA3D_VERSION,
                    "build_type"_a=VELA3D_CONFIG, "compiler"_a=VELA3D_COMPILER,
                    "flags"_a=VELA3D_FLAGS);
}

void require(bool ok, const char* what) {
    if (!ok) throw py::value_error(what);
}

py::sequence sequence(py::handle obj, Py_ssize_t length = -1) {
    require(PyTuple_CheckExact(obj.ptr()) || PyList_CheckExact(obj.ptr()),
            "expected list or tuple");
    auto seq = py::reinterpret_borrow<py::sequence>(obj);
    require(length < 0 || py::len(seq) == static_cast<std::size_t>(length),
            "invalid tuple dimensions");
    return seq;
}

Count integer(py::handle obj, Count maximum = std::numeric_limits<Count>::max()) {
    require(PyLong_CheckExact(obj.ptr()), "expected unsigned integer");
    auto x = PyLong_AsUnsignedLongLong(obj.ptr());
    if (PyErr_Occurred()) throw py::error_already_set();
    require(x <= maximum, "integer out of bounds");
    return x;
}

bool boolean(py::handle obj) {
    require(PyBool_Check(obj.ptr()), "expected bool");
    return obj.ptr() == Py_True;
}

double scalar(py::handle obj, double maximum = 1e24) {
    require(PyFloat_CheckExact(obj.ptr()) || PyLong_CheckExact(obj.ptr()), "expected number");
    const double x = PyFloat_AsDouble(obj.ptr());
    if (PyErr_Occurred()) throw py::error_already_set();
    require(std::isfinite(x) && std::abs(x) <= maximum, "non-finite or out-of-range value");
    return x;
}

Vec vec(py::handle obj) {
    auto v = sequence(obj, 3);
    return {scalar(v[0]), scalar(v[1]), scalar(v[2])};
}

// Cap the aggregate copy, not only individual lists: repeated aliases at the
// binding boundary must not be able to expand into unbounded native storage.
struct Input {
    Count remaining;
    void reserve(Count n, Count width) {
        require(n <= remaining / width, "scene payload exceeds allocation limit");
        remaining -= n * width;
    }

    Strip indices(py::handle obj, std::size_t count, bool face, bool oval) {
        const auto seq = sequence(obj);
        const auto size = py::len(seq);
        require(size >= (face ? 3u : 2u) && count > 0, "empty topology");
        if (oval) require(size == (face ? 64u : 65u), "invalid oval topology");
        reserve(size, sizeof(std::size_t));
        Strip strip;
        strip.reserve(size);
        for (auto entry : seq) {
            auto i = integer(entry, count - 1);
            if (oval) require(i == strip.size() % 64, "invalid oval index");
            strip.push_back(static_cast<std::size_t>(i));
        }
        return strip;
    }

    Shape shape(py::handle data, SourceId at, Count paints) {
        auto t = sequence(data);
        require(py::len(t) == 8 || py::len(t) == 9, "invalid shape dimensions");
        static const std::unordered_map<std::string, Kind> kinds = {
            {"point",Kind::point}, {"text",Kind::text}, {"mesh",Kind::mesh},
            {"rect",Kind::rect}, {"line",Kind::line}, {"polyline",Kind::polyline},
            {"polygon",Kind::polygon}, {"ellipse",Kind::ellipse}, {"circle",Kind::circle}
        };
        require(PyUnicode_CheckExact(t[0].ptr()), "invalid shape kind");
        const auto kind = kinds.find(t[0].cast<std::string>());
        require(kind != kinds.end(), "unknown shape kind");
        Shape s{};
        s.kind = kind->second;
        s.at = at;
        auto vertices = sequence(t[1]);
        auto faces = sequence(t[2]);
        auto paths = sequence(t[3]);
        if (!t[4].is_none()) {
            require(s.kind == Kind::circle || s.kind == Kind::ellipse, "invalid oval kind");
            require(!py::len(vertices) && py::len(faces) <= 1 && py::len(paths) <= 1,
                    "invalid lazy oval topology");
            auto o = sequence(t[4], 3);
            s.oval = Oval{vec(o[0]), vec(o[1]), vec(o[2])};
        } else {
            const auto n = py::len(vertices);
            require(n > 0, "empty vertex buffer");
            if (s.kind == Kind::point || s.kind == Kind::text)
                require(n == 1 && !py::len(faces) && !py::len(paths), "invalid anchor");
            if (s.kind == Kind::line) require(n == 2, "invalid line");
            reserve(n, sizeof(Vec));
            s.vertices.reserve(n);
            for (auto vertex : vertices) s.vertices.push_back(vec(vertex));
        }
        const auto n = s.oval ? 64 : s.vertices.size();
        reserve(py::len(faces), sizeof(std::pair<Strip, Paint>));
        s.faces.reserve(py::len(faces));
        for (auto face : faces) {
            auto pair = sequence(face, 2);
            Paint color;
            if (!pair[1].is_none()) {
                require(paints > 0, "empty palette");
                color = integer(pair[1], paints - 1);
            }
            s.faces.emplace_back(indices(pair[0], n, true, s.oval.has_value()), color);
        }
        reserve(py::len(paths), sizeof(Strip));
        s.paths.reserve(py::len(paths));
        for (auto path : paths)
            s.paths.push_back(indices(path, n, false, s.oval.has_value()));
        s.simple_stroke = boolean(t[5]);
        s.round_cap = boolean(t[6]);
        s.paint_server = boolean(t[7]);
        if (py::len(t) == 9) {
            require(s.kind == Kind::mesh && !s.faces.empty(), "contours require mesh faces");
            const auto options = sequence(t[8]);
            require(py::len(options) == 5, "invalid contour options");
            auto& c = s.contours;
            const auto flags = sequence(options[0]);
            require(py::len(flags) <= 4, "too many contour filters");
            for (auto flag : flags) {
                require(PyUnicode_CheckExact(flag.ptr()), "invalid contour filter");
                const auto name = flag.cast<std::string>();
                if (name == "silhouette") c.silhouette = true;
                else if (name == "crease") c.crease = true;
                else if (name == "material") c.material = true;
                else if (name == "border") c.border = true;
                else require(false, "unknown contour filter");
            }
            const double angle = scalar(options[1], 180);
            require(angle >= 0, "invalid crease angle");
            c.crease_cosine = std::cos(angle * std::numbers::pi / 180.0);
            if (!options[2].is_none()) {
                const auto groups = sequence(options[2]);
                require(py::len(groups) == s.faces.size(), "invalid material group count");
                reserve(s.faces.size(), sizeof(std::size_t));
                c.groups.reserve(s.faces.size());
                for (auto g : groups)
                    c.groups.push_back(integer(g, std::numeric_limits<std::size_t>::max()));
            }
            c.hidden = boolean(options[3]);
            c.textured = boolean(options[4]);
            for (const auto& path : s.paths)
                require(path.size() == 2, "mesh contours require edge pairs");
        }
        return s;
    }
};

Scene decode(const py::dict& data, int digits, Count storage) {
    Scene scene{};
    scene.at = 0;
    scene.digits = digits;
    auto camera = [](py::handle value) -> Camera {
        auto c = sequence(value, 5);
        double z0 = scalar(c[3]), z1 = scalar(c[4]);
        require(z0 >= 1e-15 && z0 < z1, "invalid clipping range");
        return {vec(c[0]), vec(c[1]), vec(c[2]), z0, z1, 1};
    };
    auto lens = [](py::handle value) -> Lens {
        auto l = sequence(value, 5);
        Lens result{scalar(l[0]), scalar(l[1]), scalar(l[2], 1.5e24),
                    scalar(l[3], 1.5e24), boolean(l[4])};
        require(result.fx > 0 && result.fy > 0, "invalid lens");
        return result;
    };
    scene.camera = camera(data["camera"]);
    scene.lens = lens(data["lens"]);
    if (!data["viewport"].is_none()) {
        auto v = sequence(data["viewport"], 4);
        Bounds b{scalar(v[0]), scalar(v[1]), scalar(v[2]), scalar(v[3])};
        require(b[2] > 0 && b[3] > 0, "invalid viewport");
        scene.viewport = b;
    }
    Input input{storage};
    if (!data["orbit"].is_none()) {
        auto o = sequence(data["orbit"], 2);
        auto degrees = sequence(o[1]);
        const auto samples = py::len(degrees);
        const bool timeline = data.contains("timeline") && boolean(data["timeline"]);
        require(samples >= (timeline ? 1u : 2u) && samples <= 2048, "invalid orbit samples");
        input.reserve(samples, sizeof(Rotation));
        Orbit motion{scalar(o[0]), {}};
        motion.rotations.reserve(samples);
        for (auto angle : degrees) {
            const auto radians = positive_mod(scalar(angle, 2e24), 360.0) * (std::numbers::pi / 180.0);
            motion.rotations.push_back(model::trig(radians));
        }
        scene.orbit = std::move(motion);
    }
    auto paints = integer(data["paints"], std::numeric_limits<std::size_t>::max());
    auto shapes = sequence(data["shapes"]);
    input.reserve(py::len(shapes), sizeof(Shape));
    scene.shapes.reserve(py::len(shapes));
    for (auto entry : shapes)
        scene.shapes.push_back(input.shape(entry, scene.shapes.size() + 2, paints));
    if (data.contains("motion")) {
        require(scene.orbit.has_value(), "missing sample clock");
        scene.dynamic = true;
        const auto count = scene.orbit->rotations.size() + 1;
        const auto motion = sequence(data["motion"], 4);
        if (!motion[0].is_none()) {
            input.reserve(count, sizeof(Camera));
            for (auto item : sequence(motion[0], count)) scene.cameras.push_back(camera(item));
        }
        if (!motion[1].is_none()) {
            input.reserve(count, sizeof(Lens));
            for (auto item : sequence(motion[1], count)) scene.lenses.push_back(lens(item));
        }
        for (auto table : sequence(motion[2])) {
            input.reserve(count, sizeof(Matrix));
            auto& track = scene.transforms.emplace_back();
            track.reserve(count);
            for (auto item : sequence(table, count)) {
                auto m = sequence(item, 4);
                track.push_back(Matrix{vec(m[0]), vec(m[1]), vec(m[2]), vec(m[3])});
            }
        }
        std::size_t i = 0;
        for (auto index : sequence(motion[3], scene.shapes.size())) {
            if (!index.is_none()) {
                require(!scene.transforms.empty(), "missing transform track");
                const auto track = integer(index, scene.transforms.size() - 1);
                auto& shape = scene.shapes[i];
                input.reserve(shape.vertices.size(), sizeof(Vec));
                shape.motion = scene.motions.size();
                scene.motions.push_back({i, static_cast<std::size_t>(track),
                                         std::move(shape.vertices), shape.oval});
            }
            ++i;
        }
    }
    return scene;
}

py::object encode(const Payload& value) {
    if (auto p = std::get_if<std::string>(&value)) return py::str(*p);
    if (auto p = std::get_if<Anchor>(&value)) return py::make_tuple(p->x, p->y);
    if (auto p = std::get_if<Line>(&value)) return py::make_tuple(p->a, p->b);
    py::dict attrs;
    for (auto& [key, v] : std::get<Attributes>(value)) attrs[py::str(key)] = v;
    return attrs;
}

py::list encode(const Result& result) {
    py::list frames;
    for (auto& frame : result.frames) {
        py::list entries;
        for (auto& e : frame.entries) {
            const char* channel = e.kind == Channel::surface ? "surface" :
                                  e.kind == Channel::hidden ? "hidden" :
                                  e.kind == Channel::stroke ? "stroke" : "anchor";
            entries.append(py::make_tuple(e.shape, channel, e.paint, encode(e.payload), e.trace));
        }
        frames.append(py::make_tuple(frame.continuous, entries));
    }
    return frames;
}

py::dict run(const py::dict& data, const py::dict& options,
             const py::dict& state, py::object cancel) {
    const auto start = Clock::now();
    const auto steps = integer(state["steps"]), allocated = integer(state["allocated"]);
    auto limits = state["limits"].cast<py::dict>();
    Budget budget{{integer(limits["steps"]), integer(limits["allocation"]),
                   integer(limits["string"])}, steps, allocated, {}};
    require(cancel.is_none() || PyCallable_Check(cancel.ptr()), "invalid cancellation callback");
    const bool callback = !cancel.is_none();
    budget.cancelled = [&] {
        py::gil_scoped_acquire lock;
        if (PyErr_CheckSignals() != 0) throw py::error_already_set();
        if (!callback) return false;
        const int flag = PyObject_IsTrue(cancel().ptr());
        if (flag < 0) throw py::error_already_set();
        return flag != 0;
    };
    py::dict out;
    auto error = [&](const char* code, SourceId at, const char* reason) {
        out["error"] = py::make_tuple(code, at, budget.frame, reason);
    };
    bool running = false;
    try {
        auto digits = static_cast<int>(integer(options["projection_digits"], 6));
        // One transient copy of the input. Small limits must still allow
        // valid scenes to reach the precise logical charge that fails.
        // Lazy oval strips are implicit in Python but explicit in this buffer.
        const auto limit = std::min<Count>(budget.limits.allocation,
                                            std::numeric_limits<Count>::max() / 4);
        auto scene = decode(data, digits, std::max<Count>(4 * limit, 1u << 20));
        std::shared_ptr<WorkerPool> pool;
        if (!callback && options.contains("pool"))
            pool = options["pool"].cast<std::shared_ptr<WorkerPool>>();
        const auto packed = Clock::now();
        Result result;
        running = true;
        {
            py::gil_scoped_release release;
            result = render_scene(scene, budget, pool.get());
        }
        running = false;
        const auto computed = Clock::now();
        out["parallel_frames"] = result.parallel_frames;
        out["frames"] = encode(result);
        out["frame_refs"] = result.frame_refs;
        out["build_info"] = build_info();
        out["pack"] = std::chrono::duration<double>(packed - start).count();
        out["kernel"] = std::chrono::duration<double>(computed - packed).count();
    } catch (const Failure& exc) {
        const char* code = exc.code == ErrorCode::geometry ? "E_3D" :
                           exc.code == ErrorCode::budget ? "E_BUDGET" : "E_BACKEND";
        error(code, exc.at, exc.what());
        if (exc.metric) out["budget"] = py::make_tuple(exc.metric, exc.used);
    } catch (py::error_already_set& exc) {
        if (!running) throw;
        // Restore Python signals and user exceptions after the adapter has
        // applied the work counters, without treating them as kernel failures.
        out["exception"] = exc.value();
    } catch (const std::bad_alloc&) {
        error("E_BUDGET", budget.current, "三维内核内存不足");
    } catch (const py::builtin_exception&) {
        throw; // malformed low-level binding input
    } catch (const std::exception& exc) {
        error("E_BACKEND", budget.current, exc.what());
    }
    out["counters"] = py::dict("steps"_a=budget.steps - steps,
                               "allocated"_a=budget.allocated - allocated);
    return out;
}
} // namespace

PYBIND11_MODULE(_vela_native3d, m) {
    m.attr("API_VERSION") = 7;
    py::class_<WorkerPool, std::shared_ptr<WorkerPool>>(m, "FramePool")
        .def(py::init<std::size_t>());
    model::bind_model(m);
    m.def("build_info", &build_info);
    m.def("render_scene", &run, py::arg("scene"), py::arg("options"),
          py::arg("state"), py::arg("cancel") = py::none());
    m.def("_format", [](double x, int digits) {
        require(std::isfinite(x) && digits >= 0 && digits <= 10, "invalid format arguments");
        return py::make_tuple(fmt(x, digits), round_decimal(x, digits));
    });
}
