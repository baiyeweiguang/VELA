#include "vela3d/extend/frames.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>
#include <vector>

namespace vela3d::extend {
using core::lerp;
using core::norm;
using core::xyz;

namespace {

double length(const Vec &v) { return norm(v[0], v[1], v[2]); }

// Each span is a quadratic or cubic Bezier. Use de Casteljau evaluation so
// interpolation remains local even for a small curve far from the origin.
struct Span {
    Vec a, b, c, d;
    bool quadratic = false;

    Vec point(double t) const {
        const Vec ab = lerp(a, b, t), bc = lerp(b, c, t);
        const Vec abc = lerp(ab, bc, t);
        return quadratic ? abc : lerp(abc, lerp(bc, lerp(c, d, t), t), t);
    }

    Vec derivative(double t) const {
        const Vec ab = sub(b, a), bc = sub(c, b);
        const Vec first = lerp(ab, bc, t);
        return quadratic ? mul(first, 2) : mul(lerp(first, lerp(bc, sub(d, c), t), t), 3);
    }

    Vec tangent(const Context &ctx, double t) const {
        Vec v = derivative(t);
        // A repeated end handle has zero derivative. Use the first nonzero
        // one-sided derivative, including the cubic with three equal handles.
        if (v == Vec{}) {
            if (t == 0) v = c == a ? sub(d, a) : sub(c, a);
            else if (t == 1) v = quadratic ? sub(c, a) : (d == b ? sub(d, a) : sub(d, b));
            else {
                const Vec first = sub(sub(c, b), sub(b, a));
                const Vec second = sub(sub(d, c), sub(c, b));
                v = quadratic ? first : lerp(first, second, t);
                if (v == Vec{}) v = sub(second, first);
            }
        }
        return ctx.unit(v);
    }

    // Five-point Gauss-Legendre integration on one short parameter interval.
    double distance(double lo, double hi, int depth = 0) const {
        const double mid = (lo + hi) * .5, half = (hi - lo) * .5;
        const Vec center = derivative(mid);
        // At a cusp speed is continuous but not differentiable. Isolate
        // tangent reversals before applying the smooth quadrature rule.
        const Vec left = derivative(lo), right = derivative(hi);
        if (depth < 16 && (dot(left, right) < 0 || dot(left, center) < 0 || dot(center, right) < 0))
            return distance(lo, mid, depth + 1) + distance(mid, hi, depth + 1);
        const auto pair = [&](double x) {
            return length(derivative(mid - half * x)) + length(derivative(mid + half * x));
        };
        return half * (0.5688888888888889 * length(center)
                     + 0.47862867049936647 * pair(0.5384693101056831)
                     + 0.23692688505618908 * pair(0.9061798459386640));
    }
};

Span catmull(const Polygon &p, size_t i, bool closed) {
    // Centripetal knots prevent overshoot near closely spaced control points.
    const size_t n = p.size();
    const Vec &a = p[i], &b = p[(i + 1) % n];
    const Vec edge = sub(b, a);
    const double h = std::sqrt(length(edge));
    const auto handle = [&](const Vec &adjacent) {
        const double k = std::sqrt(length(adjacent));
        return add(mul(adjacent, h / k * (h / (h + k))), mul(edge, k / (h + k)));
    };
    const Vec start = !closed && i == 0 ? edge : handle(sub(a, p[(i + n - 1) % n]));
    const Vec end = !closed && i + 2 == n ? edge : handle(sub(p[(i + 2) % n], b));
    return {a, add(a, mul(start, 1. / 3)), sub(b, mul(end, 1. / 3)), b};
}

struct Sample {
    double distance;
    Vec tangent, axis;
};

Vec carry(const Context &ctx, const Sample &previous, const Vec &t) {
    // A cusp reverses the tangent. Keep the previous X rather than choosing
    // an arbitrary rotation axis or dividing by a vanishing 1 + cos(angle).
    if (1 + dot(previous.tangent, t) < 1e-12)
        return ctx.unit(cross(t, cross(previous.axis, t)));
    return transport_axis(ctx, previous.axis, previous.tangent, t);
}

struct Curve {
    static constexpr size_t bins = 32;
    bool bezier, closed;
    Polygon points;
    std::vector<Span> spans;
    std::vector<Sample> samples;
    double twist = 0;

    Curve(const Context &ctx, bool bezier, bool closed, Polygon controls)
        : bezier(bezier), closed(closed), points(std::move(controls)) {
        const size_t n = bezier ? 1 : points.size() - !closed;
        ctx.charge(32 * n * bins, 128 * n + 64 * (n * bins + 1));
        spans.reserve(n);
        samples.reserve(n * bins + 1);
        if (bezier) {
            spans.push_back({points[0], points[1], points[2], points.back(), points.size() == 3});
        } else {
            for (size_t i = 0; i < n; ++i) {
                if (points[i] == points[(i + 1) % points.size()])
                    ctx.error("Adjacent catmullRom control points cannot coincide");
            }
        }
        for (size_t i = 0; i < n; ++i) {
            if (i && i % 32 == 0) ctx.charge(0);  // cancellation while building a long spline
            if (!bezier) spans.push_back(catmull(points, i, closed));
            const Span &span = spans.back();
            if (i == 0) {
                const Vec t = span.tangent(ctx, 0);
                samples.push_back({0, t, first_axis(ctx, t)});
            }
            for (size_t j = 1; j <= bins; ++j) {
                const double hi = double(j) / bins;
                const auto &prev = samples.back();
                const double d = prev.distance + span.distance(double(j - 1) / bins, hi);
                const Vec t = span.tangent(ctx, hi);
                samples.push_back({d, t, carry(ctx, prev, t)});
            }
        }
        if (!(samples.back().distance > 0)) ctx.error("Curve length must be positive");
        if (closed) {
            const auto &start = samples.front();
            const Vec end = carry(ctx, samples.back(), start.tangent);
            twist = std::atan2(dot(start.tangent, cross(end, start.axis)), dot(end, start.axis));
        }
    }

    struct Location {
        const Span &span;
        const Sample &base;
        double t;
    };

    Location locate(double u) const {
        if (u == 0 || (closed && u == 1)) return {spans.front(), samples.front(), 0};
        if (u == 1) return {spans.back(), samples.back(), 1};
        const double goal = u * samples.back().distance;
        const auto it = std::lower_bound(samples.begin() + 1, samples.end(), goal,
            [](const Sample &s, double d) { return s.distance < d; });
        const size_t bin = size_t(it - samples.begin()) - 1;
        const Sample &base = samples[bin];
        const Span &span = spans[bin / bins];
        const double start = double(bin % bins) / bins;
        const double wanted = goal - base.distance, width = it->distance - base.distance;
        if (wanted <= 0) return {span, base, start};
        double lo = start, hi = start + 1. / bins;
        if (wanted == width) return {span, *it, hi};
        double t = start + wanted / width / bins;
        // Invert arc length with a bracketed Newton step, including when a
        // repeated handle causes the speed near the endpoint to approach zero.
        for (int i = 0; i < 16; ++i) {
            const double diff = span.distance(start, t) - wanted;
            if (std::abs(diff) <= width * 1e-14) break;
            if (diff > 0) hi = t;
            else lo = t;
            const double speed = length(span.derivative(t));
            const double next = speed > 0 ? t - diff / speed : lo;
            t = lo < next && next < hi ? next : (lo + hi) * .5;
        }
        return {span, base, t};
    }

    Vec point(const Context &ctx, const Location &loc) const {
        const auto p = loc.span.point(loc.t);
        for (double v : p)
            if (!(std::abs(v) <= 1e24)) ctx.error("Curve sample exceeds the 3D coordinate range");
        return p;
    }

    Polygon spaced(const Context &ctx, size_t n) const {
        ctx.capacity(std::max<size_t>(3, n + 1));
        ctx.charge(128 * (n + 1), 192 * (n + 1));
        Polygon result;
        result.reserve(n + 1);
        for (size_t i = 0; i <= n; ++i) {
            if (i && i % 128 == 0) ctx.charge(0);
            result.push_back(point(ctx, locate(double(i) / n)));
        }
        return result;
    }

    py::object evaluate(py::object vm, Py_ssize_t at, std::string_view name, py::list args) const {
        Context ctx{vm, at};
        ctx.arity(args, name, name == "getLength" ? 0 : 1);
        if (name == "getLength") {
            ctx.charge();
            return py::float_(samples.back().distance);
        }
        if (name == "getSpacedPoints") {
            const auto values = spaced(ctx, ctx.segments(args[0], 1));
            py::list out(values.size());
            for (size_t i = 0; i < values.size(); ++i) out[i] = xyz(values[i]);
            return out;
        }
        double u = ctx.number(args[0]);
        if (u < 0 || u > 1) ctx.error("Arc length fraction must be in [0,1]");
        if (closed && u == 1) u = 0;
        if (name == "getFrameAt") ctx.charge(176, 768);
        else {
            ctx.capacity(3);
            ctx.charge(128, 192);
        }
        const Location loc = locate(u);
        if (name == "getPointAt") return xyz(point(ctx, loc));
        const Vec t = loc.span.tangent(ctx, loc.t);
        if (name == "getTangentAt") return xyz(t);
        if (name != "getFrameAt") ctx.error("Unknown 3D curve method");
        const Vec x = twist_axis(carry(ctx, loc.base, t), t, twist * u);
        const Vec y = cross(t, x), p = point(ctx, loc);
        // Reuse VELA's column-major matrix value for multiplication, inverse
        // and direct use as a 3D transform, including animated transforms.
        return py::module_::import("vela.matrix").attr("Matrix")(py::make_tuple(
            x[0], x[1], x[2], 0., y[0], y[1], y[2], 0., t[0], t[1], t[2], 0.,
            p[0], p[1], p[2], 1.));
    }
};

}  // namespace

py::object curves(const Context &ctx, std::string_view name, py::list args) {
    const bool bezier = name == "bezier";
    ctx.arity(args, name, 1, bezier ? 1 : 2);
    bool closed = false;
    if (!bezier && !ctx.missing(args, 1)) {
        if (!py::isinstance<py::bool_>(args[1])) ctx.error("The closed argument of catmullRom must be a boolean");
        closed = args[1].ptr() == Py_True;
    }
    if (!py::isinstance<py::list>(args[0])) ctx.error("Expected an array of 3D control points");
    const auto input = py::reinterpret_borrow<py::list>(args[0]);
    const size_t n = input.size();
    if (bezier && n != 3 && n != 4) ctx.error("bezier requires 3 or 4 control points");
    if (!bezier && n < 2) ctx.error("catmullRom requires at least two control points");
    ctx.charge(4 * n, 128 * n);
    Polygon points;
    points.reserve(n);
    for (auto item : input) points.push_back(ctx.point(item));
    if (closed && points.front() == points.back()) points.pop_back();
    if (closed && points.size() < 3) ctx.error("A closed catmullRom curve requires at least three control points");
    if (bezier && std::all_of(points.begin(), points.end(),
            [&](const Vec &p) { return p == points.front(); })) ctx.error("Curve length must be positive");
    return py::cast(Curve(ctx, bezier, closed, std::move(points)));
}

std::optional<Polygon> curve_path(const Context &ctx, py::handle value) {
    if (!py::isinstance<Curve>(value)) return std::nullopt;
    return value.cast<const Curve &>().spaced(ctx, 64);
}

void bind_curves(py::module_ &m) {
    py::class_<Curve>(m, "Curve")
        .def("_evaluate", &Curve::evaluate)
        .def("_snapshot", [](const Curve &curve) {
            return py::make_tuple(curve.bezier, curve.closed, curve.points);
        });
}
}  // namespace vela3d::extend
