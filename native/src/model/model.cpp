#include "vela3d/model.hpp"
#include "vela3d/budget.hpp"
#include "velavm/sincos.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>

namespace vela3d::model {

// Both interpreters own their budget, cancellation and source context. Account
// for whole buffers before allocating them, never after returning to the VM.
void Context::charge(Count steps, Count size) const {
    vm.attr("charge")(at, steps, size);
}

void Context::capacity(Count n, Count added) const {
    vm.attr("capacity")(n, at, added);
}

void Context::reserve(Count vertices, Count faces) const {
    capacity(std::max<Count>({vertices, faces, 3}));
    charge(8 * vertices + 6 * faces, 224 * vertices + 256 * faces);
}

void Context::error(const std::string &message, const char *code) const {
    auto exc = py::module_::import("vela.model").attr("VelaError");
    auto value = exc(at, message, code);
    PyErr_SetObject(exc.ptr(), value.ptr());
    throw py::error_already_set();
}

void Context::arity(py::list args, std::string_view name, int lo, int hi) const {
    if (hi < 0) hi = lo;
    auto n = PyList_GET_SIZE(args.ptr());
    if (lo <= n && n <= hi) return;
    auto expected = std::to_string(lo);
    if (lo != hi) expected += " 至 " + std::to_string(hi);
    error(std::string(name) + " 需要 " + expected + " 个参数，实际收到 " + std::to_string(n) + " 个");
}

double Context::number(py::handle value) const {
    if (!PyFloat_CheckExact(value.ptr()) || !(std::abs(PyFloat_AS_DOUBLE(value.ptr())) <= 1e24))
        error("三维参数需要绝对值不超过 1e24 的有限数值");
    return PyFloat_AS_DOUBLE(value.ptr());
}

double Context::positive(py::handle value) const {
    double x = number(value);
    if (x <= 0) error("长度或半径必须为正数");
    return x;
}

int Context::segments(py::handle value, int minimum) const {
    double x = number(value);
    if (x < minimum || x > 4096 || x != std::trunc(x))
        error("分段数需要 " + std::to_string(minimum) + " 到 4096 之间的整数");
    return static_cast<int>(x);
}

bool Context::missing(py::list args, size_t index) const {
    if (index >= args.size()) return true;
    py::handle value = args[index];
    return !PyFloat_CheckExact(value.ptr()) &&
           value.is(py::module_::import("vela.values").attr("UNDEFINED"));
}

Vec Context::point(py::handle value) const {
    if (!PyList_Check(value.ptr()) || PyList_GET_SIZE(value.ptr()) != 3)
        error("需要 3 个坐标分量的数组");
    return {number(PyList_GET_ITEM(value.ptr(), 0)), number(PyList_GET_ITEM(value.ptr(), 1)),
            number(PyList_GET_ITEM(value.ptr(), 2))};
}

std::array<double, 2> Context::point2(py::handle value) const {
    if (!PyList_Check(value.ptr()) || PyList_GET_SIZE(value.ptr()) != 2)
        error("需要 2 个坐标分量的数组");
    return {number(PyList_GET_ITEM(value.ptr(), 0)), number(PyList_GET_ITEM(value.ptr(), 1))};
}

Vec Context::unit(const Vec &v) const {
    double scale = std::max({std::abs(v[0]), std::abs(v[1]), std::abs(v[2])});
    if (!scale || !std::isfinite(scale)) error("零向量或非有限向量无法归一化");
    Vec scaled{v[0] / scale, v[1] / scale, v[2] / scale};
    double length = norm(scaled[0], scaled[1], scaled[2]);
    return {scaled[0] / length, scaled[1] / length, scaled[2] / length};
}

py::list xyz(const Vec &v) {
    py::list result(3);
    for (int i = 0; i < 3; ++i) result[i] = v[i];
    return result;
}

Rotation trig(double angle) {
    auto [s, c] = velavm::sincos_pair(angle);
    return {s, c};
}

void bind_model(py::module_ &m) {
    m.def("model", [](py::object vm, Py_ssize_t at, std::string_view name,
                      py::list args) -> py::object {
        Context ctx{vm, at};
        if (name == "bezier" || name == "catmullRom") return curves(ctx, name, args);
        if (name == "transform" || name == "join" || name == "raycast" || name == "faceNormal")
            return operations(ctx, name, args);
        if (name == "uv") return uv(ctx, args);
        if (name == "extrude") return extrude(ctx, args);
        if (name == "sweep" || name == "surface" || name == "loft")
            return surfaces(ctx, name, args);
        if (name == "project" || name == "camera.project" || name == "bounds" ||
            name == "dot" || name == "cross" || name == "normalize")
            return queries(ctx, name, args);
        return solids(ctx, name, args);
    });
    m.def("direction", [](Py_ssize_t at, const Vec &value) {
        try {
            const Vec v = unit_direction(value, at);
            return py::make_tuple(v[0], v[1], v[2]);
        } catch (const Failure &e) {
            Context{py::none(), at}.error(e.what(), "E_3D");
        }
    });
    m.def("check_camera", [](Py_ssize_t at, const Vec &eye, const Vec &target, const Vec &up) {
        try {
            (void)camera_axes(Camera{eye, target, up, 0, 0, static_cast<SourceId>(at)});
        } catch (const Failure &e) {
            Context{py::none(), at}.error(e.what(), "E_3D");
        }
    });
    bind_mesh_cache(m);
    bind_curves(m);
    bind_shadows(m);
    bind_pose(m);
    bind_assemblies(m);
    bind_panels(m);
    m.def("transform_value", [](py::object vm, Py_ssize_t at, py::object value) {
        Context ctx{vm, at};
        return transform_value(ctx, value);
    });
    m.def("compose", [](py::object vm, Py_ssize_t at, py::tuple parent, py::tuple local) {
        Context ctx{vm, at};
        return compose(ctx, parent, local);
    });
    m.def("geometry", [](py::object vm, Py_ssize_t at, std::string_view kind,
                         py::list values, py::dict attrs, py::tuple matrix) {
        Context ctx{vm, at};
        return geometry(ctx, kind, values, attrs, matrix);
    });
    m.def("oval_axes", [](py::object vm, Py_ssize_t at, py::list values, py::tuple matrix) {
        Context ctx{vm, at};
        return oval_axes(ctx, values, matrix);
    });
    m.def("painted_faces", [](py::object vm, Py_ssize_t at, py::object scene,
                              py::object shape, py::iterable indices) {
        Context ctx{vm, at};
        return painted_faces(ctx, scene, shape, indices);
    });
}
}  // namespace vela3d::model
