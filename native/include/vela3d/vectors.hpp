#pragma once

#include "geometry.hpp"

#include <algorithm>
#include <cmath>
#include <string_view>

namespace vela3d {
// The ordinary builtin and the numeric plan must scale, round and divide
// identically, including subnormals. An invalid plan resumes in the VM.
inline std::optional<Vec> normalized(const Vec& v) {
    const double scale = std::max({std::abs(v[0]), std::abs(v[1]), std::abs(v[2])});
    if (!scale || !std::isfinite(scale)) return std::nullopt;
    Vec scaled{v[0] / scale, v[1] / scale, v[2] / scale};
    const double length = norm(scaled[0], scaled[1], scaled[2]);
    return Vec{scaled[0] / length, scaled[1] / length, scaled[2] / length};
}

// Account for a returned array before the builtin's arithmetic, in exactly
// the same order in the model adapter and in the fast VM dispatch.
template<class Capacity, class Charge>
void vector_cost(std::string_view name, Capacity capacity, Charge charge) {
    if (name != "dot") capacity(3);
    charge(name == "dot" ? 6 : name == "normalize" ? 8 : 9, 192);
}
} // namespace vela3d
