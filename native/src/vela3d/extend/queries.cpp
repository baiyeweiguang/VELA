#include "vela3d/extend/model.hpp"
#include "vela3d/extend/vectors.hpp"
#include "vela3d/core/camera.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>

namespace vela3d::extend {
using core::Bounds;
using core::Camera;
using core::Count;
using core::Lens;
using core::SourceId;
using core::Vec;
using core::View;
using core::add;
using core::cross;
using core::dot;
using core::mul;
using core::project_point;
using core::sub;
using core::unit_direction;
using core::xyz;

namespace {

py::dict bounds(const Context &ctx, py::list args) {
    ctx.arity(args, "bounds", 1);
    py::object vertices = py::none();
    if (PyDict_Check(args[0].ptr())) vertices = args[0].attr("get")("vertices");
    if (!PyList_Check(vertices.ptr()) || !py::len(vertices))
        ctx.error("bounds expects a geometry object with a nonempty vertices list");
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
    if (!PyDict_Check(args[0].ptr())) ctx.error("The first argument to project must be a camera configuration object");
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
                    ctx.error("Expected an array of 4 coordinate components");
                for (auto n : value) ctx.number(n);
            }
            box = py::reinterpret_borrow<py::object>(value);
        } else {
            const auto label = py::str(key)[py::slice(0, 64, 1)].cast<std::string>();
            ctx.error("project does not support camera field " + label);
        }
    }
    if (box.is_none() && ctx.vm.attr("canvas").is_none() && !(fx && fy && cx && cy))
        ctx.error("Outside a canvas, project requires viewBox or all four of fx, fy, cx and cy");
    const auto canvas = viewport(ctx, box);
    const auto [x, y, width, height] = canvas.box;
    if (std::min(width, height) <= 0) ctx.error("3D canvas width and height must be positive", "E_3D");
    camera.up = unit_direction(camera.up, ctx.at);
    if (!(1e-15 <= camera.near && camera.near < camera.far))
        ctx.error("Expected 1e-15 <= near < far", "E_3D");
    const bool ortho = mode.equal(py::str("ortho"));
    // tan(radians(30)), rounded to binary64 as in Scene's default lens.
    double focal = height / (2 * 0x1.279a74590331cp-1);
    if (ortho) focal /= 10.0;
    const Lens lens{fx.value_or(focal), fy.value_or(focal),
                    cx.value_or(x + width / 2), cy.value_or(y + height / 2), ortho};
    // View checks the camera basis first, before !intrinsic diagnostics.
    const View projection(camera, lens, canvas.clip ? std::optional(canvas.box) : std::nullopt);
    if (!ortho && !mode.equal(py::str("perspective")))
        ctx.error("!intrinsic mode must be ortho or perspective", "E_3D");
    if ((fx || fy || cx || cy || view.contains("mode")) &&
        (std::abs(lens.cx) > 1e24 || std::abs(lens.cy) > 1e24))
        ctx.error("3D parameters must be finite numbers with absolute value at most 1e24", "E_3D");
    if (std::min(lens.fx, lens.fy) <= 0) ctx.error("Focal lengths or orthographic scale factors must be positive", "E_3D");
    return project_point(ctx, projection, point);
}

}  // namespace

py::object queries(Context &ctx, std::string_view name, py::list args) {
    if (name == "bounds") return bounds(ctx, args);
    if (name == "project") return project(ctx, args);
    if (name != "dot" && name != "cross" && name != "normalize") ctx.error("Unsupported 3D query");
    ctx.arity(args, name, name == "normalize" ? 1 : 2);
    vector_cost(name, [&](Count n) { ctx.capacity(n, n); },
                [&](Count work, Count size) { ctx.charge(work, size); });
    if (name == "normalize") return xyz(ctx.unit(ctx.point(args[0])));
    const Vec a = ctx.point(args[0]), b = ctx.point(args[1]);
    if (name == "dot") return py::float_(dot(a, b));
    return xyz(cross(a, b));
}

}  // namespace vela3d::extend
