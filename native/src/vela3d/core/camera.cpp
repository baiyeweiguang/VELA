#include "vela3d/core/camera.hpp"

#include <pybind11/stl.h>

#include <cmath>
#include <numbers>

namespace vela3d::core {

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

namespace {
// Scene coordinates also accept decimal strings. Keep the SVG lexer shared
// with !camera, while ordinary numerical coordinates take the native path.
double scalar(const Context &ctx, py::handle value) {
    if (PyFloat_Check(value.ptr())) {
        const double n = PyFloat_AS_DOUBLE(value.ptr());
        if (std::abs(n) <= 1e24) return n;
    } else if (PyUnicode_Check(value.ptr())) {
        return py::module_::import("vela.geometry").attr("scalar")(value, ctx.at).cast<double>();
    }
    ctx.error("3D parameters must be finite numbers with absolute value at most 1e24", "E_3D");
}

Vec camera_point(const Context &ctx, py::handle value) {
    if (PyUnicode_Check(value.ptr()))
        return py::module_::import("vela.geometry").attr("vector")(value, ctx.at).cast<Vec>();
    if (!(PyList_Check(value.ptr()) || PyTuple_Check(value.ptr())) || py::len(value) != 3)
        ctx.error("Expected 3 coordinate components", "E_3D");
    const auto p = py::reinterpret_borrow<py::sequence>(value);
    return {scalar(ctx, p[0]), scalar(ctx, p[1]), scalar(ctx, p[2])};
}

Camera rotate(const Camera &camera, double degrees) {
    const double angle = positive_mod(degrees, 360.0) * (std::numbers::pi / 180.0);
    return orbit(camera, trig(angle));
}

}  // namespace

py::object live_project(const Context &ctx, py::list args) {
    const py::object canvas = ctx.vm.attr("canvas");
    if (canvas.is_none()) ctx.error("Call camera.project inside an svg canvas", "E_3D");
    if (py::len(args) != 1 && py::len(args) != 2)
        ctx.error("camera.project expects [x,y,z] and an optional orbit angle", "E_3D");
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

}  // namespace vela3d::core
