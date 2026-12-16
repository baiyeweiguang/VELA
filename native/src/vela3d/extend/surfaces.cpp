#include "vela3d/extend/frames.hpp"

#include <algorithm>
#include <cmath>
#include <numbers>
#include <vector>

namespace vela3d::extend {
using core::norm;
using core::xyz;

namespace {

using Profile = std::vector<std::array<double, 2>>;

enum class Split { quad, ac, bd };

// Keep convex planar quads. On a concave cell only the interior diagonal
// gives aligned normals. For twisted cells prefer the better aligned pair.
Split diagonal(Context &ctx, const Vec &a, const Vec &b, const Vec &c, const Vec &d) {
    const auto ab = sub(b, a), ac = sub(c, a), ad = sub(d, a);
    const auto bc = sub(c, b), bd = sub(d, b), cd = sub(d, c);
    const auto [shortest, longest] = std::minmax(
        {dot(ab, ab), dot(bc, bc), dot(cd, cd), dot(ad, ad)});
    if (shortest < 1e-30) ctx.error("Adjacent surface vertices coincide");

    const auto abc = cross(ab, ac), acd = cross(ac, ad);
    const auto abd = cross(ab, ad), bcd = cross(bc, bd);
    const double along_ac = dot(abc, acd), along_bd = dot(abd, bcd);
    const double area2 = std::max({dot(abc, abc), dot(acd, acd), dot(abd, abd), dot(bcd, bcd)});
    if (area2 < 1e-60) ctx.error("Degenerate surface mesh cell");
    const double volume = dot(abc, ad);
    if (volume * volume <= 1e-20 * area2 * longest) {
        if (std::min(along_ac, along_bd) > 0) return Split::quad;
        if (std::max(along_ac, along_bd) <= 0) ctx.error("Self-intersecting or degenerate surface mesh cell");
    }
    return along_ac >= along_bd ? Split::ac : Split::bd;
}

py::dict grid(Context &ctx, const Polygon &points, size_t cols, size_t rows,
              bool wrap_u, bool wrap_v, bool flip = false) {
    const size_t nu = cols - !wrap_u, nv = rows - !wrap_v;
    py::list vertices(points.size()), ids(points.size());
    for (size_t i = 0; i < points.size(); ++i) {
        vertices[i] = xyz(points[i]);
        ids[i] = py::float_(static_cast<double>(i));
    }
    const auto indices = [&](std::initializer_list<size_t> corners) {
        py::list result(corners.size());
        size_t i = 0;
        for (size_t index : corners) result[i++] = ids[index];
        return result;
    };

    py::list faces;
    size_t count = nu * nv;  // reserve() charged one face per cell.
    for (size_t j = 0; j < nv; ++j) {
        ctx.charge();
        const size_t bottom = j * cols, top = (j + 1) % rows * cols;
        for (size_t i = 0; i < nu; ++i) {
            const size_t k = (i + 1) % cols;
            size_t a = bottom + i, b = bottom + k, c = top + k, d = top + i;
            if (flip) std::swap(b, d);
            const auto split = diagonal(ctx, points[a], points[b], points[c], points[d]);
            if (split == Split::quad) {
                faces.append(indices({a, b, c, d}));
            } else {
                ctx.capacity(++count);
                ctx.charge(6, 256);
                if (split == Split::ac) {
                    faces.append(indices({a, b, c}));
                    faces.append(indices({a, c, d}));
                } else {
                    faces.append(indices({b, c, d}));
                    faces.append(indices({b, d, a}));
                }
            }
        }
    }
    py::dict result;
    result["vertices"] = vertices;
    result["faces"] = faces;
    if (count > nu * nv) {
        // Explicit grid edges suppress artificial triangulation lines in SVG.
        const size_t n = nu * rows + nv * cols;
        ctx.capacity(n);
        ctx.charge(3 * n, 160 * n);
        py::list edges(n);
        size_t e = 0;
        for (size_t j = 0; j < rows; ++j) {
            for (size_t i = 0; i < cols; ++i) {
                const size_t start = j * cols + i;
                if (i < nu) edges[e++] = indices({start, j * cols + (i + 1) % cols});
                if (j < nv) edges[e++] = indices({start, (j + 1) % rows * cols + i});
            }
        }
        result["edges"] = edges;
    }
    return result;
}

py::dict loft(Context &ctx, py::list args) {
    ctx.arity(args, "loft", 1);
    if (!py::isinstance<py::list>(args[0])) ctx.error("loft requires at least two cross-section rings");
    const auto rings = py::reinterpret_borrow<py::list>(args[0]);
    const size_t rows = rings.size();
    if (rows < 2 || !py::isinstance<py::list>(rings[0])) ctx.error("loft requires at least two cross-section rings");
    const size_t cols = py::len(rings[0]);
    ctx.charge(rows);
    for (auto ring : rings) {
        if (cols < 3 || !py::isinstance<py::list>(ring) || py::len(ring) != cols) {
            ctx.error("All loft rings must have the same vertex count and at least three vertices each");
        }
    }
    ctx.reserve(cols * rows, cols * (rows - 1));
    Polygon points;
    points.reserve(cols * rows);
    for (auto ring : rings) {
        for (auto point : py::reinterpret_borrow<py::list>(ring)) points.push_back(ctx.point(point));
    }
    return grid(ctx, points, cols, rows, true, false, true);
}

py::dict surface(Context &ctx, py::list args) {
    ctx.arity(args, "surface", 3, 4);
    ctx.vm.attr("require_callback")(args[0], ctx.at);
    bool u = false, v = false;
    if (!ctx.missing(args, 3)) {
        constexpr auto invalid = "surface accepts only the boolean options closedU and closedV";
        if (!py::isinstance<py::dict>(args[3])) ctx.error(invalid);
        const auto opts = py::reinterpret_borrow<py::dict>(args[3]);
        if (opts.size() > 2) ctx.error(invalid);
        for (auto [key, value] : opts) {
            if (!py::isinstance<py::bool_>(value)) ctx.error(invalid);
            if (key.equal(py::str("closedU"))) u = value.ptr() == Py_True;
            else if (key.equal(py::str("closedV"))) v = value.ptr() == Py_True;
            else ctx.error(invalid);
        }
    }
    const size_t nu = ctx.segments(args[1], u ? 3 : 1);
    const size_t nv = ctx.segments(args[2], v ? 3 : 1);
    const size_t cols = nu + !u, rows = nv + !v;
    ctx.reserve(cols * rows, nu * nv);
    const auto call = ctx.vm.attr("bind_callback")(args[0], ctx.at, cols * rows);
    Polygon points;
    points.reserve(cols * rows);
    for (size_t j = 0; j < rows; ++j) {
        for (size_t i = 0; i < cols; ++i) {
            py::list uv(2);
            uv[0] = static_cast<double>(i) / nu;
            uv[1] = static_cast<double>(j) / nv;
            // The callback may reuse a mutable array, so copy before the next call.
            points.push_back(ctx.point(call(uv)));
        }
    }
    return grid(ctx, points, cols, rows, u, v);
}

// Accumulate the finite terms of a winding sum or loop length as a short
// expansion. Keeping the low parts prevents cancellation changing winding,
// and avoids dependence on the host's long double precision.
class Sum {
    std::vector<double> parts;
public:
    void push(double x) {
        size_t used = 0;
        for (double y : parts) {
            if (std::abs(x) < std::abs(y)) std::swap(x, y);
            const double s = x + y, tail = y - (s - x);
            if (tail != 0) parts[used++] = tail;
            x = s;
        }
        parts.resize(used);
        if (x != 0) parts.push_back(x);
    }

    double value() const {
        double high = 0;
        for (size_t n = parts.size(); n > 0; --n) {
            const double x = parts[n - 1], sum = high + x;
            const double residual = x - (sum - high);
            high = sum;
            if (residual == 0) continue;
            // At a halfway tie the sign of the remaining tail decides rounding.
            if (n > 1 && std::signbit(residual) == std::signbit(parts[n - 2])) {
                const double step = residual * 2, next = high + step;
                if (next - high == step) high = next;
            }
            break;
        }
        return high;
    }
};

template <size_t Dim>
auto read_points(Context &ctx, py::handle values) {
    if (!py::isinstance<py::list>(values) || py::len(values) < 2) {
        ctx.error("Expected at least two " + std::to_string(Dim) + "D points");
    }
    const size_t n = py::len(values);
    ctx.charge(4 * n, 128 * n);
    std::vector<std::array<double, Dim>> points;
    points.reserve(n);
    for (auto p : py::reinterpret_borrow<py::list>(values)) {
        if constexpr (Dim == 2) points.push_back(ctx.point2(p));
        else points.push_back(ctx.point(p));
    }
    return points;
}

template <class Points>
bool close_ring(Context &ctx, Points &points) {
    if (points.front() != points.back()) return false;
    points.pop_back();
    if (points.size() < 3 || std::all_of(points.begin(), points.end(), [&](const auto &p) {
            return p == points[0] || p == points[1];
        })) {
        ctx.error("A closed contour or path needs at least three points");
    }
    return true;
}

// Parallel-transport the profile axes. Distribute residual twist over the
// length of a closed path so the final ring joins the first without a seam.
Polygon sweep_points(Context &ctx, const Polygon &path, bool closed, const Profile &profile) {
    const size_t n = path.size(), count = n - !closed;
    Polygon dirs(count), tangents(n), axes(n);
    std::vector<double> lengths(count);
    Sum total;
    for (size_t i = 0; i < count; ++i) {
        const Vec part = sub(path[(i + 1) % n], path[i]);
        const double length = norm(part[0], part[1], part[2]);
        if (length < 1e-15) ctx.error("Adjacent sweep path points cannot coincide");
        lengths[i] = length;
        dirs[i] = mul(part, 1 / length);
        if (closed) total.push(length);
    }
    for (size_t i = 0; i < n; ++i) {
        if (!closed && (i == 0 || i + 1 == n)) {
            tangents[i] = i == 0 ? dirs.front() : dirs.back();
        } else {
            const Vec t = add(dirs[(i + n - 1) % n], dirs[i]);
            if (norm(t[0], t[1], t[2]) < 1e-12) ctx.error("The sweep path cannot double back on itself");
            tangents[i] = ctx.unit(t);
        }
    }
    const auto &first = tangents.front();
    axes[0] = first_axis(ctx, first);
    for (size_t i = 1; i < n; ++i) {
        axes[i] = transport_axis(ctx, axes[i - 1], tangents[i - 1], tangents[i]);
    }
    double twist = 0, distance = 0;
    if (closed) {
        const Vec end = transport_axis(ctx, axes.back(), tangents.back(), first);
        twist = std::atan2(dot(first, cross(end, axes[0])), dot(end, axes[0])) / total.value();
    }

    Polygon points;
    points.reserve(n * profile.size());
    for (size_t i = 0; i < n; ++i) {
        if (i) distance += lengths[i - 1];
        const Vec x = twist_axis(axes[i], tangents[i], twist * distance);
        const Vec y = cross(tangents[i], x);
        for (auto [u, v] : profile) {
            const Vec point = add(path[i], add(mul(x, u), mul(y, v)));
            for (double value : point) {
                if (!(std::abs(value) <= 1e24)) ctx.error("3D parameters must be finite numbers with absolute value at most 1e24");
            }
            points.push_back(point);
        }
    }
    return points;
}

py::dict sweep(Context &ctx, py::list args) {
    ctx.arity(args, "sweep", 2, 3);
    auto samples = curve_path(ctx, args[1]);
    auto path = samples ? std::move(*samples) : read_points<3>(ctx, args[1]);
    const bool closed = close_ring(ctx, path);
    Profile profile;
    bool flip = false;
    if (py::isinstance<py::list>(args[0])) {
        if (args.size() != 2) ctx.error("sweep accepts a segment count only with a circular tube radius");
        profile = read_points<2>(ctx, args[0]);
        close_ring(ctx, profile);
        const auto [x0, y0] = profile.front();
        auto prev = profile.back();
        Sum area;
        for (const auto &point : profile) {
            const auto [x, y] = point;
            area.push((y - y0) * (prev[0] - x0) - (x - x0) * (prev[1] - y0));
            prev = point;
        }
        const double winding = area.value();
        if (profile.size() < 3 || winding == 0) ctx.error("A sweep profile needs at least three points and nonzero area");
        flip = winding < 0;
    } else {
        const double radius = ctx.positive(args[0]);
        const size_t n = ctx.missing(args, 2) ? 16 : ctx.segments(args[2]);
        ctx.charge(4 * n, 128 * n);
        profile.reserve(n);
        for (size_t i = 0; i < n; ++i) {
            const auto [s, c] = trig(2 * std::numbers::pi * i / n);
            profile.push_back({radius * c, radius * s});
        }
    }
    const size_t cols = profile.size(), rows = path.size();
    ctx.reserve(cols * rows, cols * (rows - !closed));
    ctx.charge(32 * rows, 640 * rows);
    return grid(ctx, sweep_points(ctx, path, closed, profile), cols, rows, true, closed, flip);
}

}  // namespace

py::object surfaces(Context &ctx, std::string_view name, py::list args) {
    if (name == "loft") return loft(ctx, args);
    if (name == "sweep") return sweep(ctx, args);
    if (name == "surface") return surface(ctx, args);
    ctx.error("Unknown std:3d surface function");
}

}  // namespace vela3d::extend
