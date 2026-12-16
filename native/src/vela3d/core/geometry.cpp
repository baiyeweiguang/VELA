#include "vela3d/core/geometry.hpp"
#include "vela3d/core/budget.hpp"

#include <algorithm>
#include <cmath>
#include <stdexcept>

namespace vela3d::core {

double positive_mod(double x, double modulus) {
    const double value = std::fmod(x, modulus);
    if (value < 0.0) return value + modulus;
    return value == 0.0 ? 0.0 : value;
}

double norm(double x, double y, double z) {
    // Match math.hypot closely even on platforms with 64-bit long double.
    // Power-of-two scaling bounds the squares by 1. A leading 1 allows
    // FastTwoSum to recover each addition's residual without sorting.
    const double largest = std::max({std::abs(x), std::abs(y), std::abs(z)});
    if (largest == 0.0 || !std::isfinite(largest)) return largest;
    int exponent;
    std::frexp(largest, &exponent);
    double high = 1.0, low = 0.0;
    for (double value : {x, y, z}) {
        const double scaled = std::ldexp(value, -exponent);
        const double square = scaled * scaled;
        const double sum = high + square;
        low += (high - sum) + square;
        low += std::fma(scaled, scaled, -square);
        high = sum;
    }
    high -= 1.0;
    const double root = std::sqrt(high + low);
    // Correct the last bit using the residual of the squared result.
    const double residual = std::fma(-root, root, high) + low;
    return std::ldexp(root + residual / (2.0 * root), exponent);
}

// The ordinary builtin and the numeric plan must scale, round and divide
// identically, including subnormals. An invalid plan resumes in the VM.
std::optional<Vec> normalized(const Vec& v) {
    const double scale = std::max({std::abs(v[0]), std::abs(v[1]), std::abs(v[2])});
    if (!scale || !std::isfinite(scale)) return std::nullopt;
    Vec scaled{v[0] / scale, v[1] / scale, v[2] / scale};
    const double length = norm(scaled[0], scaled[1], scaled[2]);
    return Vec{scaled[0] / length, scaled[1] / length, scaled[2] / length};
}

namespace {
constexpr Vec X{1, 0, 0}, Y{0, 1, 0}, Z{0, 0, 1};

}  // namespace

Vec unit_direction(const Vec& v, SourceId at) {
    const double length = norm(v[0], v[1], v[2]);
    if (length < 1e-30 || !std::isfinite(length)) {
        throw Failure(ErrorCode::geometry, at, "Degenerate direction vector. Check the view direction, up vector, light direction or face vertices");
    }
    return mul(v, 1.0 / length);
}

Camera orbit(const Camera& camera, Rotation rotation) {
    const auto [s, c] = rotation;
    const Vec v = sub(camera.eye, camera.target);
    const auto& axis = camera.up;
    const Vec relative = add(add(mul(v, c), mul(cross(axis, v), s)),
                             mul(axis, dot(axis, v) * (1.0 - c)));
    Camera next = camera;
    next.eye = add(camera.target, relative);
    return next;
}

std::optional<Interval> interval(const Vec& a, const Vec& b,
                                 std::span<const Plane> planes, Budget* budget, SourceId at) {
    double lo = 0.0, hi = 1.0;
    for (const auto& [n, k] : planes) {
        if (budget) budget->poll(at);
        const double u = dot(n, a) + k, v = dot(n, b) + k;
        if (u < 0.0 && v < 0.0) return std::nullopt;
        if (u < 0.0) lo = std::max(lo, u / (u - v));
        if (v < 0.0) hi = std::min(hi, u / (u - v));
        if (lo >= hi) return std::nullopt;
    }
    return Interval{lo, hi};
}

std::pair<Polygon, Polygon> split(std::span<const Vec> points, std::span<const double> distances,
                                  Budget* budget, SourceId at) {
    if (points.empty() || distances.size() != points.size()) {
        throw std::logic_error("invalid polygon split");
    }
    std::pair<Polygon, Polygon> out;
    auto& [inside, outside] = out;
    inside.reserve(points.size());
    Vec a = points.back();
    double u = distances.back();
    for (std::size_t i = 0; i < points.size(); ++i) {
        if (budget) budget->poll(at);
        const auto& b = points[i];
        const double v = distances[i];
        if ((u < 0.0 && v > 0.0) || (v < 0.0 && u > 0.0)) {
            // Compute the shared vertex exactly once to avoid cracks.
            const Vec cut = lerp(a, b, u / (u - v));
            inside.push_back(cut);
            outside.push_back(cut);
        }
        if (v >= 0.0) inside.push_back(b);
        if (v <= 0.0) outside.push_back(b);
        a = b;
        u = v;
    }
    return out;
}

std::array<Vec, 3> camera_axes(const Camera& cam) {
    const Vec forward = unit_direction(sub(cam.target, cam.eye), cam.at);
    const Vec side = cross(forward, cam.up);
    if (norm(side[0], side[1], side[2]) < 1e-12) {
        throw Failure(ErrorCode::geometry, cam.at, "Camera up vector cannot be parallel to the view direction");
    }
    const Vec right = unit_direction(side, cam.at);
    return {right, cross(right, forward), forward};
}

View::View(const Camera& cam, const Lens& optics, const std::optional<Bounds>& rect)
    : camera(cam), lens(optics), viewport(rect), axes(camera_axes(cam)) {
    planes.reserve(viewport ? 6 : 2);
    planes.emplace_back(Z, -cam.near);
    planes.emplace_back(mul(Z, -1), cam.far);
    if (viewport) {
        const auto [x, y, w, h] = *viewport;
        auto clip = [&](const Vec& axis, double margin) {
            if (lens.ortho) planes.emplace_back(axis, margin);
            else planes.emplace_back(add(axis, mul(Z, margin)), 0.0);
        };
        clip(mul(X, lens.fx), lens.cx - x);
        clip(mul(X, -lens.fx), x + w - lens.cx);
        clip(mul(Y, -lens.fy), lens.cy - y);
        clip(mul(Y, lens.fy), y + h - lens.cy);
    }
}

Vec View::direction(const Vec& v) const {
    return {dot(axes[0], v), dot(axes[1], v), dot(axes[2], v)};
}

Vec View::local(const Vec& p) const {
    return direction(sub(p, camera.eye));
}

Vec View::project(const Vec& p) const {
    const auto [x, y, z] = p;
    if (z <= 0.0) {
        throw Failure(ErrorCode::geometry, camera.at, "Insufficient precision at the near clipping plane. Rescale the coordinates");
    }
    const double k = lens.ortho ? 1.0 : 1.0 / z;
    return {lens.cx + lens.fx * x * k, lens.cy - lens.fy * y * k, lens.ortho ? -z : k};
}

Polygon View::polygon(std::span<const Vec> points, Budget& budget, SourceId at) const {
    // Only materialize a new perimeter when a clipping plane actually cuts it.
    Polygon result;
    std::vector<double> distances;
    for (const auto& [n, k] : planes) {
        bool needs_clip = false;
        for (const auto& p : points) {
            budget.poll(at);
            if (dot(n, p) + k < 0.0) {
                needs_clip = true;
                break;
            }
        }
        if (!needs_clip) continue;
        distances.clear();
        distances.reserve(points.size());
        for (const auto& p : points) {
            budget.poll(at);
            distances.push_back(dot(n, p) + k);
        }
        result = split(points, distances, &budget, at).first;
        if (result.size() < 3) return {};
        points = result;
    }
    if (result.empty()) {
        result.reserve(points.size());
        for (const auto& p : points) {
            budget.poll(at);
            result.push_back(project(p));
        }
    } else {
        for (auto& p : result) {
            budget.poll(at);
            p = project(p);
        }
    }
    return result;
}

std::optional<std::pair<Vec, Vec>> View::segment(const Vec& a, const Vec& b) const {
    const auto span = interval(a, b, planes);
    if (!span) return std::nullopt;
    return std::pair{project(lerp(a, b, span->first)), project(lerp(a, b, span->second))};
}

bool View::contains(const Vec& p) const {
    for (const auto& [n, k] : planes) {
        if (!(dot(n, p) + k >= 0.0)) return false;
    }
    return true;
}

}  // namespace vela3d::core
