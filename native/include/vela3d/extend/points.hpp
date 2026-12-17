#pragma once

#include "vela3d/extend/model.hpp"

#include <algorithm>

namespace vela3d::extend {

using Profile = std::vector<std::array<double, 2>>;

template <size_t Dim>
auto read_points(const Context &ctx, py::handle values, core::Count sectors = 0) {
    if (!py::isinstance<py::list>(values) || py::len(values) < 2)
        ctx.error("Expected at least two " + std::to_string(Dim) + "D points");
    const auto input = py::reinterpret_borrow<py::list>(values);
    const core::Count n = input.size();
    // A lathe already knows the face count before copying its profile.
    if (sectors) ctx.capacity(sectors * (n - 1));
    ctx.charge(4 * n, 128 * n);
    std::vector<std::array<double, Dim>> points;
    points.reserve(n);
    for (auto p : input) {
        if constexpr (Dim == 2) points.push_back(ctx.point2(p));
        else points.push_back(ctx.point(p));
    }
    return points;
}

template <class Points>
bool close_ring(const Context &ctx, Points &points) {
    if (points.front() != points.back()) return false;
    points.pop_back();
    if (points.size() < 3 || std::all_of(points.begin(), points.end(), [&](const auto &p) {
            return p == points[0] || p == points[1];
        })) {
        ctx.error("A closed contour or path needs at least three points");
    }
    return true;
}

}  // namespace vela3d::extend
