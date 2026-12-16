#include "vela3d/core/scene.hpp"
#include "vela3d/core/budget.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>
#include <vector>

namespace vela3d::core {
namespace {

using UV = std::array<double, 2>;

// Keep the SVG lexer for string coordinates. A numeric list needs no calls
// back into the interpreter beyond the batch's normal allocation charge.
py::tuple panel_uv(py::object vm, Py_ssize_t at, py::object data, size_t count, Bounds box) {
    Context ctx{vm, at};
    ctx.charge(2 * count, 160 * count);
    constexpr auto mismatch = "mesh uv requires one coordinate pair per vertex";
    if (!py::isinstance<py::list>(data)) ctx.error(mismatch, "E_3D");
    const auto rows = py::reinterpret_borrow<py::list>(data);
    const bool flat = rows.size() && !py::isinstance<py::list>(rows[0]);
    if (rows.size() != (flat ? 2 * count : count)) ctx.error(mismatch, "E_3D");
    py::object scalar, vector;
    auto number = [&](py::handle item) {
        if (PyFloat_Check(item.ptr())) {
            const double x = PyFloat_AS_DOUBLE(item.ptr());
            if (std::abs(x) <= 1e24) return x;
        }
        if (!scalar) scalar = py::module_::import("vela.geometry").attr("scalar");
        return scalar(item, at).cast<double>();
    };
    const auto [x, y, width, height] = box;
    py::tuple result(count);
    for (size_t i = 0; i < count; ++i) {
        UV pair;
        if (flat) {
            pair = {number(rows[2 * i]), number(rows[2 * i + 1])};
        } else {
            py::object row = rows[i];
            if (py::isinstance<py::list>(row) && py::len(row) == 2) {
                const auto coords = py::reinterpret_borrow<py::list>(row);
                pair = {number(coords[0]), number(coords[1])};
            } else {
                if (!vector) vector = py::module_::import("vela.geometry").attr("vector");
                pair = vector(row, at, 2).cast<UV>();
            }
        }
        const auto [u, v] = pair;
        if (u < 0 || u > 1 || v < 0 || v > 1)
            ctx.error("mesh uv[" + std::to_string(i) + "] coordinates must be in [0,1]", "E_3D");
        result[i] = py::make_tuple(x + width * u, y + height * v);
    }
    return result;
}

// Faces and tiles must advance one item at a time. Paint / SVG generation
// between items can fail, consume budget or cancel the compilation.
struct Fan {
    Context ctx;
    py::sequence faces;
    py::tuple uv;
    size_t row = 0, index = 1;

    py::tuple next() {
        while (row < faces.size()) {
            const auto face = faces[row].cast<py::sequence>();
            if (index + 1 >= face.size()) {
                ++row;
                index = 1;
                continue;
            }
            ctx.charge(3, 224);
            const auto tri = py::make_tuple(face[0], face[index], face[index + 1]);
            ++index;
            const auto [x, y] = uv[tri[0].cast<size_t>()].cast<UV>();
            const auto [a, b] = uv[tri[1].cast<size_t>()].cast<UV>();
            const auto [c, d] = uv[tri[2].cast<size_t>()].cast<UV>();
            if ((a - x) * (d - y) == (b - y) * (c - x)) {
                ctx.error("mesh uv triangle " + py::str(tri).cast<std::string>()
                          + " is degenerate. Check the coordinates and viewBox", "E_3D");
            }
            return tri;
        }
        throw py::stop_iteration();
    }
};

struct Vertex {
    Vec point;
    UV uv;
    Vec screen{};
};
using Triangle = std::array<Vertex, 3>;

// Interpolate the artwork in camera space before perspective division.
std::vector<Vertex> clip(std::vector<Vertex> poly, const View &view) {
    std::vector<Vertex> next;
    for (const auto &[normal, offset] : view.planes) {
        if (poly.empty()) break;
        next.clear();
        auto prev = poly.back();
        double dp = dot(normal, prev.point) + offset;
        for (const auto &v : poly) {
            const double dq = dot(normal, v.point) + offset;
            if ((dp < 0 && dq > 0) || (dp > 0 && dq < 0)) {
                const double t = dp / (dp - dq);
                const auto [x, y] = prev.uv;
                next.push_back({lerp(prev.point, v.point, t),
                               {x + (v.uv[0] - x) * t, y + (v.uv[1] - y) * t}});
            }
            if (dq >= 0) next.push_back(v);
            prev = v;
            dp = dq;
        }
        poly.swap(next);
    }
    return poly;
}

py::object affine(const Context &ctx, const Triangle &tri) {
    const auto [u, v] = tri[0].uv;
    const auto &p = tri[0].screen, &q = tri[1].screen, &r = tri[2].screen;
    const double du = tri[1].uv[0] - u, dv = tri[1].uv[1] - v;
    const double eu = tri[2].uv[0] - u, ev = tri[2].uv[1] - v;
    const double det = du * ev - dv * eu;
    if (det == 0) return py::none();
    const double a = ((q[0] - p[0]) * ev - (r[0] - p[0]) * dv) / det;
    const double b = ((q[1] - p[1]) * ev - (r[1] - p[1]) * dv) / det;
    const double c = ((r[0] - p[0]) * du - (q[0] - p[0]) * eu) / det;
    const double d = ((r[1] - p[1]) * du - (q[1] - p[1]) * eu) / det;
    const double e = p[0] - a * u - c * v, f = p[1] - b * u - d * v;
    for (double value : {a, b, c, d, e, f}) {
        if (!std::isfinite(value)) ctx.error("Texture projection matrix is out of range", "E_3D");
    }
    return py::make_tuple(a, b, c, d, e, f);
}

py::tuple coord(const UV &uv) { return py::make_tuple(uv[0], uv[1]); }

struct Tiles {
    Context ctx;
    View view;
    double tolerance;
    std::vector<Triangle> work;

    py::tuple next() {
        while (!work.empty()) {
            ctx.charge(12, 512);
            const auto tri = work.back();
            work.pop_back();
            // Bound the perspective error by the largest edge error divided
            // by three times minimum depth. Ties select the first edge.
            size_t edge = 0;
            double worst = 0, depth = tri[0].point[2];
            for (size_t i = 0; i < 3; ++i) {
                const auto &a = tri[i], &b = tri[(i + 1) % 3];
                const double dist = norm(a.screen[0] - b.screen[0], a.screen[1] - b.screen[1]);
                const double error = std::abs(a.point[2] - b.point[2]) * dist;
                if (error > worst) {
                    worst = error;
                    edge = i;
                }
                depth = std::min(depth, a.point[2]);
            }
            if (worst <= 3 * tolerance * depth) {
                const auto matrix = affine(ctx, tri);
                if (matrix.is_none()) continue;
                const auto uv = py::make_tuple(coord(tri[0].uv), coord(tri[1].uv), coord(tri[2].uv));
                return py::make_tuple(matrix, uv);
            }
            const auto &a = tri[edge], &b = tri[(edge + 1) % 3], &c = tri[(edge + 2) % 3];
            const Vec p = lerp(a.point, b.point, 0.5);
            const UV uv{(a.uv[0] + b.uv[0]) * 0.5, (a.uv[1] + b.uv[1]) * 0.5};
            const Vertex mid{p, uv, view.project(p)};
            if (uv == a.uv || uv == b.uv)
                ctx.error("Texture subdivision exceeds floating-point precision. Increase tolerance", "E_3D");
            work.push_back({mid, b, c});
            work.push_back({a, mid, c});
        }
        throw py::stop_iteration();
    }
};

py::object panel_tiles(py::object vm, Py_ssize_t at, py::object cam, py::object lens,
                       std::optional<Bounds> viewport, std::optional<Matrix> matrix,
                       py::list corners, double tolerance) {
    Context ctx{vm, at};
    const Camera camera{cam.attr("eye").cast<Vec>(), cam.attr("target").cast<Vec>(),
                        cam.attr("up").cast<Vec>(), cam.attr("near").cast<double>(),
                        cam.attr("far").cast<double>(), cam.attr("at").cast<SourceId>()};
    const Lens optics{lens.attr("fx").cast<double>(), lens.attr("fy").cast<double>(),
                      lens.attr("cx").cast<double>(), lens.attr("cy").cast<double>(),
                      lens.attr("ortho").cast<bool>()};
    try {
        View view(camera, optics, viewport);
        if (corners.size() < 3) ctx.error("Texture viewBox exceeds floating-point precision", "E_3D");
        std::vector<Vertex> poly;
        poly.reserve(corners.size());
        for (auto corner : corners) {
            auto [p, uv] = corner.cast<std::pair<Vec, UV>>();
            if (matrix) {
                const auto &m = *matrix;
                p = add(add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2])), m[3]);
                for (double x : p)
                    if (!(std::abs(x) <= 1e24)) ctx.error("Transformed coordinates exceed the 3D coordinate range", "E_3D");
            }
            poly.push_back({view.local(p), uv});
        }
        const double depth = poly.front().point[2];
        if (optics.ortho || std::all_of(poly.begin(), poly.end(), [depth](const Vertex &p) {
                return p.point[2] == depth;
            })) {
            Triangle tri{poly[0], poly[1], poly[2]};
            for (auto &v : tri) {
                if (optics.ortho) v.point[2] = 1;
                v.screen = view.project(v.point);
            }
            const auto coeff = affine(ctx, tri);
            if (coeff.is_none()) ctx.error("Texture viewBox exceeds floating-point precision", "E_3D");
            return py::iter(py::make_tuple(py::make_tuple(coeff, py::none())));
        }
        poly = clip(std::move(poly), view);
        for (auto &v : poly) v.screen = view.project(v.point);
        Tiles tiles{ctx, std::move(view), tolerance, {}};
        for (size_t i = 1; i + 1 < poly.size(); ++i)
            tiles.work.push_back({poly[0], poly[i], poly[i + 1]});
        return py::cast(std::move(tiles));
    } catch (const Failure &failure) {
        Context{vm, static_cast<Py_ssize_t>(failure.at)}.error(failure.what(), "E_3D");
    }
}

}  // namespace

void bind_panels(py::module_ &m) {
    py::class_<Fan>(m, "_Fan")
        .def("__iter__", [](py::object self) { return self; })
        .def("__next__", &Fan::next);
    py::class_<Tiles>(m, "_Tiles")
        .def("__iter__", [](py::object self) { return self; })
        .def("__next__", &Tiles::next);
    m.def("panel_uv", &panel_uv);
    m.def("panel_triangles", [](py::object vm, Py_ssize_t at, py::sequence faces, py::tuple uv) {
        return Fan{{vm, at}, faces, uv};
    });
    m.def("panel_tiles", &panel_tiles);
}
}  // namespace vela3d::core
