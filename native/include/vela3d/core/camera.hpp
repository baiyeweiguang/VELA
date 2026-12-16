#pragma once

#include "vela3d/core/context.hpp"

namespace vela3d::core {

// Both the live scene camera and std:3d project into the same result format.
py::object project_point(const Context &ctx, const View &view, const Vec &point);
py::object live_project(const Context &ctx, py::list args);

}  // namespace vela3d::core
