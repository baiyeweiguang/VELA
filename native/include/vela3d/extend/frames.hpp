#pragma once

#include "vela3d/extend/model.hpp"

#include <algorithm>
#include <cmath>

namespace vela3d::extend {
using core::Vec;
using core::add;
using core::cross;
using core::dot;
using core::mul;
using core::sub;
using core::trig;

// The local Z axis follows the tangent. Use the least parallel world axis
// for the initial X, then transport it by the shortest rotation.
inline Vec first_axis(const Context &ctx, const Vec &t) {
    const Vec axis = std::min({Vec{1, 0, 0}, Vec{0, 1, 0}, Vec{0, 0, 1}},
        [&](const Vec &a, const Vec &b) {
            return std::abs(dot(a, t)) < std::abs(dot(b, t));
        });
    return ctx.unit(cross(t, cross(axis, t)));
}

inline Vec transport_axis(const Context &ctx, Vec x, const Vec &a, const Vec &b) {
    const double denom = 1 + dot(a, b);
    if (denom < 1e-12) ctx.error("Adjacent sweep path segments cannot point in opposite directions");
    x = sub(x, mul(add(a, b), dot(x, b) / denom));
    return ctx.unit(cross(b, cross(x, b)));
}

inline Vec twist_axis(Vec x, const Vec &t, double angle) {
    if (angle == 0) return x;
    const auto [s, c] = trig(angle);
    return add(mul(x, c), mul(cross(t, x), s));
}

}  // namespace vela3d::extend
