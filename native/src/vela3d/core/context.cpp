#include "vela3d/core/context.hpp"
#include "common/sincos.hpp"

#include <algorithm>
#include <cmath>

namespace vela3d::core {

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
    if (lo != hi) expected += " to " + std::to_string(hi);
    const char *noun = lo == 1 && hi == 1 ? " argument, got " : " arguments, got ";
    error(std::string(name) + " expects " + expected + noun + std::to_string(n));
}

double Context::number(py::handle value) const {
    if (!PyFloat_CheckExact(value.ptr()) || !(std::abs(PyFloat_AS_DOUBLE(value.ptr())) <= 1e24))
        error("3D parameters must be finite numbers with absolute value at most 1e24");
    return PyFloat_AS_DOUBLE(value.ptr());
}

double Context::positive(py::handle value) const {
    double x = number(value);
    if (x <= 0) error("Length or radius must be positive");
    return x;
}

int Context::segments(py::handle value, int minimum) const {
    double x = number(value);
    if (x < minimum || x > 4096 || x != std::trunc(x))
        error("Segment count must be an integer from " + std::to_string(minimum) + " to 4096");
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
        error("Expected an array of 3 coordinate components");
    return {number(PyList_GET_ITEM(value.ptr(), 0)), number(PyList_GET_ITEM(value.ptr(), 1)),
            number(PyList_GET_ITEM(value.ptr(), 2))};
}

std::array<double, 2> Context::point2(py::handle value) const {
    if (!PyList_Check(value.ptr()) || PyList_GET_SIZE(value.ptr()) != 2)
        error("Expected an array of 2 coordinate components");
    return {number(PyList_GET_ITEM(value.ptr(), 0)), number(PyList_GET_ITEM(value.ptr(), 1))};
}

Vec Context::unit(const Vec& v) const {
    if (auto result = normalized(v)) return *result;
    error("Cannot normalize a zero or non-finite vector");
}

py::list xyz(const Vec &v) {
    py::list result(3);
    for (int i = 0; i < 3; ++i) result[i] = v[i];
    return result;
}

Rotation trig(double angle) {
    auto [s, c] = vela::common::sincos_pair(angle);
    return {s, c};
}

}  // namespace vela3d::core
