#pragma once

#include "vela3d/core/context.hpp"

namespace vela3d::core {

py::tuple geometry(Context &ctx, std::string_view kind, py::list values, py::dict attrs, py::tuple matrix);
py::tuple oval_axes(Context &ctx, py::list values, py::tuple matrix);
py::list painted_faces(Context &ctx, py::object scene, py::object shape, py::iterable indices);
py::tuple transform_value(Context &ctx, py::object value);
py::tuple compose(Context &ctx, py::tuple parent, py::tuple local);
Vec face_normal(const Context &ctx, const Polygon &points, Polygon &edges);

void bind_assemblies(py::module_ &m);
void bind_mesh_cache(py::module_ &m);
void bind_panels(py::module_ &m);
void bind_pose(py::module_ &m);
void bind_scene(py::module_ &m);
void bind_shadows(py::module_ &m);

}  // namespace vela3d::core
