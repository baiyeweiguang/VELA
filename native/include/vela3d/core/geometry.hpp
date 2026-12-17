#pragma once

#include "vela3d/core/types.hpp"

#include <cmath>
#include <optional>
#include <span>
#include <utility>

namespace vela3d::core {

struct Budget;

[[nodiscard]] inline Vec add(const Vec& a, const Vec& b) {
    return {a[0] + b[0], a[1] + b[1], a[2] + b[2]};
}
[[nodiscard]] inline Vec sub(const Vec& a, const Vec& b) {
    return {a[0] - b[0], a[1] - b[1], a[2] - b[2]};
}
[[nodiscard]] inline Vec mul(const Vec& a, double k) {
    return {a[0] * k, a[1] * k, a[2] * k};
}
[[nodiscard]] inline double dot(const Vec& a, const Vec& b) {
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}
[[nodiscard]] inline Vec cross(const Vec& a, const Vec& b) {
    return {a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0]};
}
[[nodiscard]] inline Vec lerp(const Vec& a, const Vec& b, double t) {
    return add(mul(a, 1.0 - t), mul(b, t));
}

// Both an orientation basis and an affine matrix start with three columns.
template<std::size_t N> requires (N == 3 || N == 4)
[[nodiscard]] inline Vec linear(const std::array<Vec, N>& m, const Vec& p) {
    return add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2]));
}

[[nodiscard]] inline std::optional<Vec> transformed_point(const Matrix& m, const Vec& p) {
    const auto result = add(linear(m, p), m[3]);
    for (double x : result)
        if (!(std::abs(x) <= 1e24)) return std::nullopt;
    return result;
}

[[nodiscard]] double positive_mod(double x, double modulus);
[[nodiscard]] double norm(double x, double y, double z = 0.0);
[[nodiscard]] std::optional<Vec> normalized(const Vec&);
[[nodiscard]] Vec unit_direction(const Vec&, SourceId);
[[nodiscard]] std::array<Vec, 3> camera_axes(const Camera&);
[[nodiscard]] Camera orbit(const Camera& camera, Rotation rotation);

[[nodiscard]] std::optional<Interval> interval(
    const Vec& a, const Vec& b, std::span<const Plane> planes,
    Budget* budget = nullptr, SourceId at = 0);

[[nodiscard]] std::pair<Polygon, Polygon> split(
    std::span<const Vec> points, std::span<const double> distances,
    Budget* budget = nullptr, SourceId at = 0);

struct View {
    Camera camera;
    Lens lens;
    std::optional<Bounds> viewport;
    std::array<Vec, 3> axes;
    std::vector<Plane> planes;

    View(const Camera&, const Lens&, const std::optional<Bounds>&);
    [[nodiscard]] Vec direction(const Vec&) const;
    [[nodiscard]] Vec local(const Vec&) const;
    [[nodiscard]] Vec project(const Vec&) const;
    [[nodiscard]] Polygon polygon(std::span<const Vec> points, Budget&, SourceId at) const;
    [[nodiscard]] std::optional<std::pair<Vec, Vec>> segment(const Vec& a, const Vec& b) const;
    [[nodiscard]] bool contains(const Vec&) const;
};

}  // namespace vela3d::core
