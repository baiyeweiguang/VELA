#pragma once

#include "vela3d/geometry.hpp"
#include <pybind11/pybind11.h>

#include <cstdint>
#include <optional>
#include <string>
#include <string_view>

namespace vela3d::model {
namespace py = pybind11;
using Count = std::uint64_t;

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
};

py::list xyz(const Vec &v);
Rotation trig(double angle);  // radians, sine then cosine
py::object solids(Context &ctx, std::string_view name, py::list args);
py::object surfaces(Context &ctx, std::string_view name, py::list args);
py::object extrude(Context &ctx, py::list args);
py::object queries(Context &ctx, std::string_view name, py::list args);

py::tuple geometry(Context &ctx, std::string_view kind, py::list values, py::dict attrs, py::tuple matrix);
py::tuple oval_axes(Context &ctx, py::list values, py::tuple matrix);
py::list painted_faces(Context &ctx, py::object scene, py::object shape, py::iterable indices);
py::tuple transform_value(Context &ctx, py::object value);
py::tuple compose(Context &ctx, py::tuple parent, py::tuple local);
void bind_pose(py::module_ &m);
void bind_assemblies(py::module_ &m);
void bind_panels(py::module_ &m);
Vec face_normal(const Context &ctx, const Polygon &points, Polygon &edges);
py::dict copy_geometry(const Context &ctx, py::handle input);
py::object operations(const Context &ctx, std::string_view name, py::list args);
py::object uv(const Context &ctx, py::list args);
py::object curves(const Context &ctx, std::string_view name, py::list args);
std::optional<Polygon> curve_path(const Context &ctx, py::handle value);
void bind_mesh_cache(py::module_ &m);
void bind_curves(py::module_ &m);
void bind_shadows(py::module_ &m);
void bind_model(py::module_ &m);
}  // namespace vela3d::model
