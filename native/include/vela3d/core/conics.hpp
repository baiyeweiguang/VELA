#pragma once

#include "vela3d/core/geometry.hpp"

#include <numbers>

namespace vela3d::core {

struct Visibility;

inline const std::vector<Interval> FULL{{0.0, 2.0 * std::numbers::pi}};

struct Ellipse {
    Vec center, a, b;
    double rx, ry, angle;
    int sweep;

    [[nodiscard]] Bounds box() const;
    [[nodiscard]] Vec point(double t) const;
    [[nodiscard]] std::vector<Interval> clipped(const View&) const;
    [[nodiscard]] std::vector<Interval> visible(
        const std::vector<Interval>& clipped, const Visibility&, Budget&, SourceId at) const;
    [[nodiscard]] Attributes attributes(Kind kind, int digits) const;
    [[nodiscard]] std::string path(
        const std::vector<Interval>& arcs, int digits, Budget&, SourceId at) const;

private:
    [[nodiscard]] Vec coefficients(const Plane&) const;
};

[[nodiscard]] std::optional<Ellipse> project(const View& view, const Oval& oval, int digits);
[[nodiscard]] const Polygon& samples(Polygon&, const Oval&, SourceId, Budget&);

}  // namespace vela3d::core
