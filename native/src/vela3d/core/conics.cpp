#include "vela3d/core/conics.hpp"
#include "vela3d/core/budget.hpp"
#include "vela3d/core/paths.hpp"
#include "vela3d/core/visibility.hpp"

#include <algorithm>
#include <cmath>
#include <limits>
#include <string_view>

namespace vela3d::core {
namespace {
constexpr double tau = 2.0 * std::numbers::pi;
using Arcs = std::vector<Interval>;

// Angular intervals satisfying c + a cos(t) + b sin(t) > 0.
Arcs positive(const Vec& coefficients) {
    const auto [c, a, b] = coefficients;
    const double radius = norm(a, b);
    if (c <= -radius) return {};
    if (c >= radius) return FULL;
    const double half = std::acos(-c / radius);
    const double start = positive_mod(std::atan2(b, a) - half, tau);
    const double end = start + 2.0 * half;
    if (end <= tau) return {{start, end}};
    return {{0.0, end - tau}, {start, tau}};
}

// Python evaluates float ** 2 via libm pow. Allowing the compiler to
// strength-reduce it to x*x can shift the principal axis by a few ulps.
double square(double x) {
    const volatile double exponent = 2.0;
    return std::pow(x, exponent);
}

Vec evaluate(const Vec& center, const Vec& a, const Vec& b, double t) {
    return add(center, add(mul(a, std::cos(t)), mul(b, std::sin(t))));
}
}  // namespace

const Polygon& samples(Polygon& vertices, const Oval& oval, SourceId at, Budget& budget) {
    if (vertices.empty()) {
        const auto& [center, a, b] = oval;
        constexpr std::size_t count = 64;
        budget.charge(at, count, count * 128);
        vertices.reserve(count);
        for (std::size_t i = 0; i < count; ++i) {
            const double t = tau * static_cast<double>(i) / count;
            vertices.push_back(evaluate(center, a, b, t));
        }
    }
    return vertices;
}

std::optional<Ellipse> project(const View& view, const Oval& oval, int digits) {
    const Vec c = view.local(oval.center);
    const Vec u = view.direction(oval.a), v = view.direction(oval.b);
    const Lens& lens = view.lens;
    const double radius = norm(u[2], v[2]);
    if (c[2] + radius < view.camera.near || c[2] - radius > view.camera.far) return std::nullopt;

    Vec p, a, b;
    if (lens.ortho) {
        p = {lens.cx + lens.fx * c[0], lens.cy - lens.fy * c[1], -c[2]};
        a = {lens.fx * u[0], -lens.fy * u[1], -u[2]};
        b = {lens.fx * v[0], -lens.fy * v[1], -v[2]};
    } else {
        if (c[2] <= radius) return std::nullopt;
        const double q = u[2] / c[2], r = v[2] / c[2];
        const double d = 1.0 - q * q - r * r;
        if (d < 1e-12) return std::nullopt;
        const double root = std::sqrt(d);

        // Complete the square for the perspective image of the unit circle.
        // The third component tracks reciprocal depth throughout the mapping.
        p = {lens.fx * c[0] / c[2], -lens.fy * c[1] / c[2], 1.0 / c[2]};
        auto axis = [&](const Vec& w) {
            return sub({lens.fx * w[0] / c[2], -lens.fy * w[1] / c[2], 0.0}, mul(p, w[2] / c[2]));
        };
        a = axis(u);
        b = axis(v);
        const Vec shift = mul(add(mul(a, q), mul(b, r)), 1.0 / d);
        p = add(sub(p, shift), {lens.cx, lens.cy, 0.0});
        a = add(mul(a, 1.0 / root), mul(shift, q / (1.0 + root)));
        b = add(mul(b, 1.0 / root), mul(shift, r / (1.0 + root)));
    }

    // The determinant gives a more stable minor radius for edge-on views.
    const double xx = square(a[0]) + square(b[0]);
    const double yy = square(a[1]) + square(b[1]);
    const double off = a[0] * a[1] + b[0] * b[1];
    const double det = a[0] * b[1] - a[1] * b[0];
    const double major = std::sqrt((xx + yy + norm(xx - yy, 2.0 * off)) / 2.0);
    if (!major || !std::isfinite(major) || std::abs(det) <= 1e-12 * square(major)) {
        return std::nullopt;
    }
    const double minor = std::abs(det) / major;
    if (round_decimal(minor, digits) == 0.0) return std::nullopt;
    const double angle = std::atan2(2.0 * off, xx - yy) * (180.0 / std::numbers::pi) / 2.0;
    return Ellipse{p, a, b, major, minor, angle, det > 0.0 ? 1 : 0};
}

Bounds Ellipse::box() const {
    const double w = norm(a[0], b[0]), h = norm(a[1], b[1]);
    return {center[0] - w, center[1] - h, center[0] + w, center[1] + h};
}

Vec Ellipse::point(double t) const {
    return evaluate(center, a, b, t);
}

Vec Ellipse::coefficients(const Plane& plane) const {
    const auto& [n, k] = plane;
    return {dot(n, center) + k, dot(n, a), dot(n, b)};
}

Arcs Ellipse::clipped(const View& view) const {
    Arcs result;
    auto outside = [&](const Vec& n, double k) {
        const Arcs spans = positive(coefficients({n, k}));
        result.insert(result.end(), spans.begin(), spans.end());
    };
    const auto& cam = view.camera;
    outside({0, 0, 1}, view.lens.ortho ? cam.near : -1.0 / cam.near);
    outside({-0.0, -0.0, -1}, view.lens.ortho ? -cam.far : 1.0 / cam.far);
    if (view.viewport) {
        const auto [x, y, w, h] = *view.viewport;
        outside({1, 0, 0}, -x - w);
        outside({-1, -0.0, -0.0}, x);
        outside({0, 1, 0}, -y - h);
        outside({-0.0, -1, -0.0}, y);
    }
    return result;
}

Arcs Ellipse::visible(const Arcs& clips, const Visibility& vis, Budget& budget, SourceId at) const {
    Arcs hidden = clips;
    for (const auto* face : vis.candidates(box())) {
        budget.charge(at, face->points.size() + 1);
        const Vec plane = coefficients(face->depth);
        const double scale = std::max(std::abs(center[2]), face->max_depth);
        Arcs spans;
        if (plane[0] + norm(plane[1], plane[2]) > 1e-10 * scale) {
            spans = positive(plane);
            // Intersect the depth interval with each edge's interior.
            for (const auto& edge : face->edges) {
                budget.charge(at, spans.size());
                const auto allowed = positive(coefficients(edge));
                if (allowed == FULL) continue;
                Arcs intersection;
                for (const auto& [l, r] : spans) {
                    budget.poll(at);
                    for (const auto& [x, y] : allowed) {
                        if (l < y && x < r) {
                            intersection.emplace_back(std::max(l, x), std::min(r, y));
                        }
                    }
                }
                spans = std::move(intersection);
                if (spans.empty()) break;
            }
        }
        if (spans == FULL) return {};
        budget.charge(at, spans.size(), 96 * spans.size());
        hidden.insert(hidden.end(), spans.begin(), spans.end());
    }
    Arcs arcs = uncovered(std::move(hidden), tau, &budget, at);
    // Joining across the parameter seam avoids a spurious stroke cap.
    if (arcs.size() > 1 && arcs.front().first == 0.0 && arcs.back().second == tau) {
        arcs.front() = {arcs.back().first, arcs.front().second + tau};
        arcs.pop_back();
    }
    return arcs;
}

Attributes Ellipse::attributes(Kind kind, int digits) const {
    const std::string x = fmt(center[0], digits), y = fmt(center[1], digits);
    std::string width = fmt(rx, digits), height = fmt(ry, digits);
    const std::string rotation = fmt(angle);
    Attributes attrs{{"cx", x}, {"cy", y}};
    if (width == height && kind == Kind::circle) {
        attrs.emplace_back("r", width);
        return attrs;
    }
    if (rotation == "90" || rotation == "-90") {
        std::swap(width, height);
    } else if (rotation != "0" && width != height) {
        attrs.emplace_back("transform", "rotate(" + rotation + " " + x + " " + y + ")");
    }
    attrs.emplace_back("rx", width);
    attrs.emplace_back("ry", height);
    return attrs;
}

std::string Ellipse::path(const Arcs& arcs, int digits, Budget& budget, SourceId at) const {
    const std::string width = fmt(rx, digits), height = fmt(ry, digits);
    const std::string rotation = width != height ? fmt(angle) : "0";
    const std::string command = "A" + width + " " + height + " " + rotation + " 0 "
                              + std::to_string(sweep) + " ";
    const bool full = arcs == FULL;
    std::string output;
    Count length = 0;
    // Stop retaining bytes on overflow but keep counting. The reference VM
    // charges the finished curve once, including on a string-budget failure.
    auto append = [&](std::string_view value) {
        if (value.size() > std::numeric_limits<Count>::max() - length) {
            throw Failure(ErrorCode::budget, at, "String too long");
        }
        length += value.size();
        if (length <= budget.limits.string) output += value;
    };
    for (const auto& [start, end] : arcs) {
        budget.poll(at);
        // Keep each arc below a half turn to avoid unstable opposite endpoints.
        const double count = std::ceil((end - start) * 3.0 / tau);
        if (!(count > 0.0 && count <= 4.0)) {
            if (count == 0.0) continue;
            throw Failure(ErrorCode::geometry, at, "Invalid elliptical arc interval");
        }
        const int n = static_cast<int>(count);
        const std::string first = xy(point(start), digits);
        std::string last = first;
        bool started = false;
        for (int i = 1; i <= n; ++i) {
            std::string p = (i == n && full) ? first : xy(point(start + (end - start) * i / n), digits);
            if (p == last) continue;
            if (!started) {
                append("M");
                append(first);
                started = true;
            }
            append(command);
            append(p);
            last = std::move(p);
        }
        if (started && full) append("Z");
    }
    if (length > budget.limits.string) budget.string(at, length);
    return output;
}

}  // namespace vela3d::core
