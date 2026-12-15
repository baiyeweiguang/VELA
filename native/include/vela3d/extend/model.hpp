#pragma once

#include "vela3d/core/context.hpp"

#include <optional>

namespace vela3d::extend {
namespace py = pybind11;
using core::Context;
using core::Polygon;

py::object model(Context &ctx, std::string_view name, py::list args);
py::object solids(Context &ctx, std::string_view name, py::list args);
py::object surfaces(Context &ctx, std::string_view name, py::list args);
py::object extrude(Context &ctx, py::list args);
py::object queries(Context &ctx, std::string_view name, py::list args);
py::dict copy_geometry(const Context &ctx, py::handle input);
py::object operations(const Context &ctx, std::string_view name, py::list args);
py::object uv(const Context &ctx, py::list args);
py::object curves(const Context &ctx, std::string_view name, py::list args);
std::optional<Polygon> curve_path(const Context &ctx, py::handle value);
void bind_curves(py::module_ &m);
void bind_vectors(py::module_ &m);

}  // namespace vela3d::extend
