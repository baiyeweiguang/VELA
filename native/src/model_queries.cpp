#include "vela3d/model.hpp"
#include "vela3d/budget.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>
#include <numbers>

namespace vela3d::model {
namespace {

py::dict bounds(const Context &ctx, py::list args) {
    ctx.arity(args, "bounds", 1);
    py::object vertices = py::none();
    if (PyDict_Check(args[0].ptr())) vertices = args[0].attr("get")("vertices");
    if (!PyList_Check(vertices.ptr()) || !py::len(vertices))
        ctx.error("bounds 需要含非空 vertices 点列的几何对象");
    const auto points = py::reinterpret_borrow<py::list>(vertices);
    ctx.capacity(3, 12);
    const auto size = points.size();
    ctx.charge(6 * size, 384);
    Vec low = ctx.point(points[0]), high = low;
    for (size_t i = 1; i < size; ++i) {
        const Vec p = ctx.point(points[i]);
        for (size_t j = 0; j < p.size(); ++j) {
            low[j] = std::min(low[j], p[j]);
            high[j] = std::max(high[j], p[j]);
        }
    }
    py::dict result;
    result["min"] = xyz(low);
    result["max"] = xyz(high);
    result["center"] = xyz(mul(add(low, high), 0.5));
    result["size"] = xyz(sub(high, low));
    return result;
}

py::object project_point(const Context &ctx, const View &view, const Vec &point) {
    const Vec p = view.local(point);
    const double depth = p[2];
    if (!(view.camera.near <= depth && depth <= view.camera.far)) return py::none();
    const Vec uv = view.project(p);
    const double k = view.lens.ortho ? 1.0 : 1.0 / depth;
    ctx.capacity(6, 6);
    py::list result(6);
    result[0] = uv[0];
    result[1] = uv[1];
    result[2] = view.lens.fx * k;
    result[3] = depth;
    result[4] = view.lens.fy * k;
    result[5] = view.contains(p);
    return result;
}

// Scene coordinates also accept decimal strings. Keep the SVG lexer shared
// with !camera, while ordinary numerical coordinates take the native path.
double scalar(const Context &ctx, py::handle value) {
    if (PyFloat_Check(value.ptr())) {
        const double n = PyFloat_AS_DOUBLE(value.ptr());
        if (std::abs(n) <= 1e24) return n;
    } else if (PyUnicode_Check(value.ptr())) {
        return py::module_::import("vela.geometry").attr("scalar")(value, ctx.at).cast<double>();
    }
    ctx.error("三维参数需要绝对值不超过 1e24 的有限数值", "E_3D");
}

Vec camera_point(const Context &ctx, py::handle value) {
    if (PyUnicode_Check(value.ptr()))
        return py::module_::import("vela.geometry").attr("vector")(value, ctx.at).cast<Vec>();
    if (!(PyList_Check(value.ptr()) || PyTuple_Check(value.ptr())) || py::len(value) != 3)
        ctx.error("需要 3 个坐标分量", "E_3D");
    const auto p = py::reinterpret_borrow<py::sequence>(value);
    return {scalar(ctx, p[0]), scalar(ctx, p[1]), scalar(ctx, p[2])};
}

Camera rotate(const Camera &camera, double degrees) {
    const double angle = positive_mod(degrees, 360.0) * (std::numbers::pi / 180.0);
    return orbit(camera, trig(angle));
}

py::object live_project(const Context &ctx, py::list args) {
    const py::object canvas = ctx.vm.attr("canvas");
    if (canvas.is_none()) ctx.error("camera.project 必须在 svg 画布内调用", "E_3D");
    if (py::len(args) != 1 && py::len(args) != 2)
        ctx.error("camera.project 需要 [x,y,z] 和可选的环绕角度", "E_3D");
    ctx.charge(32, 768);
    const Vec point = camera_point(ctx, args[0]);
    const double angle = py::len(args) == 2 ? scalar(ctx, args[1]) : 0;

    py::object scene = ctx.vm.attr("active_scene");
    if (scene.is_none()) scene = ctx.vm.attr("last_scene");
    if (scene.is_none()) {
        scene = py::module_::import("vela.space").attr("Scene")(
            ctx.vm.attr("camera"), ctx.vm.attr("lens"), canvas, ctx.at);
        ctx.vm.attr("last_scene") = scene;
    }
    const py::object index = py::getattr(scene, "sample_index", py::none());
    py::object cam = scene.attr("camera"), lens = scene.attr("lens");
    if (!index.is_none()) {
        const py::object cameras = scene.attr("cameras"), lenses = scene.attr("lenses");
        if (py::bool_(cameras)) cam = cameras[index];
        if (py::bool_(lenses)) lens = lenses[index];
    }
    Camera camera{cam.attr("eye").cast<Vec>(), cam.attr("target").cast<Vec>(),
                  cam.attr("up").cast<Vec>(), cam.attr("near").cast<double>(),
                  cam.attr("far").cast<double>(), cam.attr("at").cast<SourceId>()};
    const Lens optics{lens.attr("fx").cast<double>(), lens.attr("fy").cast<double>(),
                      lens.attr("cx").cast<double>(), lens.attr("cy").cast<double>(),
                      lens.attr("ortho").cast<bool>()};
    // Rotate twice, in scene then query order. Adding the angles instead
    // would change binary64 rounding and the result at clip boundaries.
    if (py::bool_(index)) {
        const py::object track = scene.attr("orbit");
        if (!track.is_none() && track.attr("angle").cast<double>())
            camera = rotate(camera, track.attr("degrees")(index).cast<double>());
    }
    if (angle) camera = rotate(camera, angle);
    const auto viewport = scene.attr("viewport").cast<std::optional<Bounds>>();
    return project_point(ctx, View(camera, optics, viewport), point);
}

// A partial canvas determines the lens but does not create side clipping
// planes. Explicit viewBox always overrides the root canvas.
struct Canvas {
    Bounds box{0, 0, 300, 150};
    bool clip = false;
};

Canvas viewport(const Context &ctx, py::object box) {
    Canvas canvas;
    if (box.is_none()) {
        const py::object root = ctx.vm.attr("canvas");
        if (root.is_none()) return canvas;
        py::object width = py::str(""), height = py::str("");
        for (auto attr : root.attr("attributes")) {
            const auto name = attr.attr("name").cast<std::string>();
            if (name == "viewBox") box = attr.attr("value");
            else if (name == "width") width = attr.attr("value");
            else if (name == "height") height = attr.attr("value");
        }
        if (box.is_none()) {
            auto size = py::module_::import("vela.space").attr("canvas_size");
            width = size(width, ctx.at);
            height = size(height, ctx.at);
            if (!width.is_none()) canvas.box[2] = width.cast<double>();
            if (!height.is_none()) canvas.box[3] = height.cast<double>();
            canvas.clip = !width.is_none() && !height.is_none();
            return canvas;
        }
    }
    if (PyUnicode_Check(box.ptr()))
        box = py::module_::import("vela.geometry").attr("vector")(box, ctx.at, 4);
    return {box.cast<Bounds>(), true};
}

py::object project(const Context &ctx, py::list args) {
    ctx.arity(args, "project", 2);
    if (!PyDict_Check(args[0].ptr())) ctx.error("project 的第一个参数需要相机配置对象");
    ctx.charge(64, 2048);
    const Vec point = ctx.point(args[1]);
    const auto view = py::reinterpret_borrow<py::dict>(args[0]);
    Camera camera{{0, 0, 10}, {}, {0, 1, 0}, 0.01, 1e9, static_cast<SourceId>(ctx.at)};
    std::optional<double> fx, fy, cx, cy;
    py::object box = py::none(), mode = py::str("perspective");
    for (auto [key, value] : view) {
        const auto field = key.cast<std::string_view>();
        if (field == "eye") camera.eye = ctx.point(value);
        else if (field == "target") camera.target = ctx.point(value);
        else if (field == "up") camera.up = ctx.point(value);
        else if (field == "near") camera.near = ctx.number(value);
        else if (field == "far") camera.far = ctx.number(value);
        else if (field == "fx") fx = ctx.number(value);
        else if (field == "fy") fy = ctx.number(value);
        else if (field == "cx") cx = ctx.number(value);
        else if (field == "cy") cy = ctx.number(value);
        else if (field == "mode") mode = py::reinterpret_borrow<py::object>(value);
        else if (field == "viewBox") {
            if (PyUnicode_Check(value.ptr())) {
                const auto size = py::len(value);
                ctx.charge(size, 32 * size);
            } else {
                if (!PyList_Check(value.ptr()) || py::len(value) != 4)
                    ctx.error("需要 4 个坐标分量的数组");
                for (auto n : value) ctx.number(n);
            }
            box = py::reinterpret_borrow<py::object>(value);
        } else {
            const auto label = py::str(key)[py::slice(0, 64, 1)].cast<std::string>();
            ctx.error("project 不支持相机字段 " + label);
        }
    }
    if (box.is_none() && ctx.vm.attr("canvas").is_none() && !(fx && fy && cx && cy))
        ctx.error("画布外的 project 需要 viewBox 或完整的 fx、fy、cx、cy");
    const auto canvas = viewport(ctx, box);
    const auto [x, y, width, height] = canvas.box;
    if (std::min(width, height) <= 0) ctx.error("三维画布宽高必须为正", "E_3D");
    camera.up = unit_direction(camera.up, ctx.at);
    if (!(1e-15 <= camera.near && camera.near < camera.far))
        ctx.error("需要 1e-15 ≤ near < far", "E_3D");
    const bool ortho = mode.equal(py::str("ortho"));
    // tan(radians(30)), rounded to binary64 as in Scene's default lens.
    double focal = height / (2 * 0x1.279a74590331cp-1);
    if (ortho) focal /= 10.0;
    const Lens lens{fx.value_or(focal), fy.value_or(focal),
                    cx.value_or(x + width / 2), cy.value_or(y + height / 2), ortho};
    // View checks the camera basis first, before !intrinsic diagnostics.
    const View projection(camera, lens, canvas.clip ? std::optional(canvas.box) : std::nullopt);
    if (!ortho && !mode.equal(py::str("perspective")))
        ctx.error("!intrinsic 模式需要 ortho 或 perspective", "E_3D");
    if ((fx || fy || cx || cy || view.contains("mode")) &&
        (std::abs(lens.cx) > 1e24 || std::abs(lens.cy) > 1e24))
        ctx.error("三维参数需要绝对值不超过 1e24 的有限数值", "E_3D");
    if (std::min(lens.fx, lens.fy) <= 0) ctx.error("焦距或正交比例必须为正", "E_3D");
    return project_point(ctx, projection, point);
}

}  // namespace

py::object queries(Context &ctx, std::string_view name, py::list args) {
    try {
        if (name == "bounds") return bounds(ctx, args);
        if (name == "project") return project(ctx, args);
        if (name == "camera.project") return live_project(ctx, args);
        if (name == "normalize") {
            ctx.arity(args, name, 1);
            ctx.capacity(3, 3);
            ctx.charge(8, 192);
            return xyz(ctx.unit(ctx.point(args[0])));
        }
        if (name != "dot" && name != "cross") ctx.error("不支持的三维查询");
        ctx.arity(args, name, 2);
        if (name == "cross") ctx.capacity(3, 3);
        ctx.charge(name == "dot" ? 6 : 9, 192);
        const Vec a = ctx.point(args[0]), b = ctx.point(args[1]);
        if (name == "dot") return py::float_(dot(a, b));
        return xyz(cross(a, b));
    } catch (const Failure &err) {
        Context{ctx.vm, static_cast<Py_ssize_t>(err.at)}.error(err.what(), "E_3D");
    }
}

}  // namespace vela3d::model
