#pragma once

#include "vela3d/core/budget.hpp"
#include "vela3d/core/geometry.hpp"

#include <pybind11/pybind11.h>

#include <string>
#include <string_view>

namespace vela3d::core {
namespace py = pybind11;

struct Context {
    py::object vm;
    Py_ssize_t at;
    void charge(Count steps = 1, Count size = 0) const;
    void capacity(Count n, Count added = 0) const;
    void reserve(Count vertices, Count faces) const;
    void arity(py::list args, std::string_view name, int lo, int hi = -1) const;
    [[noreturn]] void error(const std::string &message, const char *code = "E_TYPE") const;
    double number(py::handle value) const;
    double positive(py::handle value) const;
    int segments(py::handle value, int minimum = 3) const;
    bool missing(py::list args, size_t index) const;
    Vec point(py::handle value) const;
    std::array<double, 2> point2(py::handle value) const;
    Vec unit(const Vec &v) const;
    Vec transform_point(const Matrix &m, const Vec &p) const {
        if (auto result = transformed_point(m, p)) return *result;
        error("Transformed coordinates exceed the 3D coordinate range", "E_3D");
    }
};

py::list xyz(const Vec &v);
Rotation trig(double angle);  // radians, sine then cosine

}  // namespace vela3d::core
