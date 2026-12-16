#pragma once

#include "vela3d/core/types.hpp"

namespace vela3d::core {
struct Budget;
struct View;
struct Visibility;

// Includes the extra decimal places used by mesh matching and boundary sweeps.
[[nodiscard]] double round_decimal(double value, int digits);
[[nodiscard]] std::string fmt(double value, int digits = 6);
[[nodiscard]] std::string xy(const Vec& point, int digits);

// Boundary charges both each completed loop and the final string, like build_string.
// The caller charges outlines after resolving static line vs animated path.
[[nodiscard]] std::string boundary(std::span<const Polygon> pieces, int digits,
                                   Budget& budget, SourceId at);
[[nodiscard]] Payload outlines(const Shape& shape, std::span<const Vec> vertices,
                               const View& view, const Visibility& vis, int digits,
                               bool interpolate, Budget& budget, Trace* trace,
                               std::span<const unsigned char> selected, std::string& hidden,
                               Trace* hidden_trace);
} // namespace vela3d::core
