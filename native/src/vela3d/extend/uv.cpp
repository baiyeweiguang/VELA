#include "vela3d/extend/model.hpp"

#include <algorithm>
#include <cmath>
#include <map>
#include <numbers>
#include <tuple>
#include <vector>

namespace vela3d::extend {
using core::Strip;
using core::Vec;
using core::add;
using core::cross;
using core::norm;
using core::sub;
using core::xyz;

namespace {
using UV = std::array<double, 2>;
using Edge = std::pair<size_t, size_t>;
constexpr double pi = std::numbers::pi;

py::list pair(double a, double b) {
    py::list result(2);
    result[0] = a;
    result[1] = b;
    return result;
}

// Keep the seam exactly on the first (+X) meridian of the revolved solids.
double angle(double y, double x) {
    const double t = std::atan2(y, x) / (2 * pi);
    return std::abs(t) < 1e-14 ? 0.0 : t < 0 ? t + 1 : t;
}

enum class Mode { Box, Cylinder, Sphere, Torus };

struct Mapping {
    Vec low, high;
    Mode mode = Mode::Box;
    double center = 0, major = 0;

    Mapping(const Context &ctx, const Polygon &points, py::list args)
        : low(points.front()), high(low) {
        for (const auto &p : points)
            for (size_t i = 0; i < 3; ++i) {
                low[i] = std::min(low[i], p[i]);
                high[i] = std::max(high[i], p[i]);
            }
        center = (high[1] + low[1]) / 2;
        if (!ctx.missing(args, 1)) {
            py::handle name = args[1];
            if (name.equal(py::str("box"))) return;
            if (name.equal(py::str("cylinder"))) { mode = Mode::Cylinder; return; }
            if (name.equal(py::str("sphere"))) { mode = Mode::Sphere; return; }
            if (!name.equal(py::str("auto")))
                ctx.error("uv mapping must be auto, box, cylinder or sphere");
        }

        // Detect a regular Y revolution by its meridians, independent of face
        // order. Other shapes (including a planar grid) use box projection.
        size_t poles = 0, meridian = 0;
        for (const auto &p : points) {
            if (p[0] == 0 && p[2] == 0) ++poles;
            if (p[0] > 0 && p[2] == 0) ++meridian;
        }
        if (!meridian || low[1] == high[1]) return;
        const size_t sectors = (points.size() - poles) / meridian;
        if (sectors < 3 || sectors * meridian + poles != points.size()) return;
        const double half = (high[1] - low[1]) / 2;
        bool sphere = poles == 2;
        double outer = 0;
        for (const auto &p : points) {
            const double r = norm(p[0], p[2]);
            if (r) {
                const double i = sectors * angle(p[2], p[0]);
                if (std::abs(i - std::round(i)) > 1e-8) return;
                outer = std::max(outer, r);
            }
            sphere &= std::abs(norm(r, p[1] - center) - half) <= half * 1e-9;
        }
        mode = sphere ? Mode::Sphere : Mode::Cylinder;
        if (poles || meridian < 3) return;

        // Fit the circle through the outermost point and another meridian
        // sample. Extrema alone would skew a torus with an odd segment count.
        for (const auto &p : points) {
            const double r = norm(p[0], p[2]), y = p[1] - center;
            if (outer - r > 1e-10 * outer) {
                major = (outer + r - y * y / (outer - r)) / 2;
                break;
            }
        }
        if (!(major > outer / 2 && major < outer)) return;
        for (const auto &p : points) {
            const double d = norm(norm(p[0], p[2]) - major, p[1] - center);
            if (std::abs(d - (outer - major)) > outer * 1e-9) return;
        }
        mode = Mode::Torus;
    }

    double fraction(const Vec &p, size_t i) const {
        if (high[i] == low[i]) return 0.5;
        return (p[i] - low[i]) / (high[i] - low[i]);
    }

    // Use a distinct chart per side, with +Y upward on vertical faces.
    int planar(const Polygon &points, const Strip &face, std::vector<UV> &out) const {
        Vec n{};
        const Vec a = points[face.front()];
        for (size_t i = 2; i < face.size(); ++i)
            n = add(n, cross(sub(points[face[i-1]], a), sub(points[face[i]], a)));
        size_t axis = 0;
        for (size_t i = 1; i < 3; ++i)
            if (std::abs(n[i]) > std::abs(n[axis])) axis = i;
        const bool positive = n[axis] > 0;
        for (size_t i = 0; i < face.size(); ++i) {
            const auto &p = points[face[i]];
            const auto x = fraction(p, 0), y = fraction(p, 1), z = fraction(p, 2);
            if (axis == 0) out[i] = {positive ? 1-z : z, 1-y};
            if (axis == 1) out[i] = {x, positive ? z : 1-z};
            if (axis == 2) out[i] = {positive ? x : 1-x, 1-y};
        }
        return 1 + static_cast<int>(2 * axis + positive);
    }

    int map(const Polygon &points, const Strip &face, std::vector<UV> &out) const {
        if (mode == Mode::Box) return planar(points, face, out);
        size_t pole = face.size();
        bool flat = true;
        for (size_t i = 0; i < face.size(); ++i) {
            const auto &p = points[face[i]];
            flat &= p[1] == points[face[0]][1];
            double v = 1 - fraction(p, 1);
            if (!p[0] && !p[2]) pole = i;
            const double r = norm(p[0], p[2]);
            if (mode == Mode::Sphere) v = 0.5 - std::atan2(p[1] - center, r) / pi;
            if (mode == Mode::Torus) v = angle(center - p[1], r - major);
            out[i] = {angle(-p[2], p[0]), v};
        }
        if (flat && mode != Mode::Torus) return planar(points, face, out);
        // Only the seam vertices need two versions of the 0/1 coordinate.
        // At each pole use the middle longitude of that triangle's sector.
        for (size_t k = 0; k < (mode == Mode::Torus ? 2u : 1u); ++k) {
            double lo = 1, hi = 0;
            for (size_t i = 0; i < face.size(); ++i) {
                if (i == pole) continue;
                lo = std::min(lo, out[i][k]);
                hi = std::max(hi, out[i][k]);
            }
            if (hi - lo > 0.5) {
                lo = 1;
                for (size_t i = 0; i < face.size(); ++i) {
                    if (i == pole) continue;
                    if (out[i][k] == 0) out[i][k] = 1;
                    lo = std::min(lo, out[i][k]);
                }
                if (lo < 0.5) return planar(points, face, out);
                hi = 1;
            }
            if (pole != face.size()) out[pole][k] = (lo + hi) / 2;
        }
        return 0;
    }
};

bool valid(const std::vector<UV> &values) {
    const auto [x,y] = values[0];
    for (size_t j = 2; j < values.size(); ++j) {
        const auto [a,b] = values[j-1];
        const auto [c,d] = values[j];
        if ((a-x)*(d-y) == (b-y)*(c-x)) return false;
    }
    return true;
}
}  // namespace

py::object uv(const Context &ctx, py::list args) {
    ctx.arity(args, "uv", 1, 2);
    py::dict result = copy_geometry(ctx, args[0]);
    py::list vertices = result["vertices"], faces = result["faces"];
    const size_t n = vertices.size();
    ctx.charge(32 * n, 192 * n);
    Polygon points;
    points.reserve(n);
    for (auto p : vertices) points.push_back(ctx.point(p));
    if (points.empty()) ctx.error("uv requires a nonempty point sequence");
    const Mapping mapping(ctx, points, args);
    py::list coords(n), edges;
    std::vector<bool> used(n);
    for (size_t i = 0; i < n; ++i) coords[i] = py::none();
    std::map<std::tuple<size_t, int, UV>, size_t> copies;
    std::map<Edge, Edge> drawn;
    const bool logical = result.contains("edges");
    Strip face, remapped;
    std::vector<UV> values;
    for (auto item : faces) {
        auto row = py::reinterpret_borrow<py::list>(item);
        const size_t size = row.size();
        ctx.charge(36 * size, 256 * size);
        face.resize(size);
        remapped.resize(size);
        values.resize(size);
        for (size_t i = 0; i < size; ++i)
            face[i] = static_cast<size_t>(row[i].cast<double>());
        int chart = mapping.map(points, face, values);
        if (!valid(values)) {
            chart = mapping.planar(points, face, values);
            if (!valid(values)) ctx.error("uv cannot unwrap a degenerate triangle");
        }
        for (size_t i = 0; i < size; ++i) {
            const size_t index = face[i];
            auto [it, added] = copies.try_emplace(std::tuple(index, chart, values[i]), index);
            if (added) {
                if (used[index]) {
                    it->second = vertices.size();
                    ctx.capacity(vertices.size() + 1);
                    ctx.charge(4, 320);
                    vertices.append(xyz(points[index]));
                    coords.append(py::none());
                }
                used[index] = true;
                coords[it->second] = pair(values[i][0], values[i][1]);
            }
            remapped[i] = it->second;
            row[i] = static_cast<double>(it->second);
        }
        // Pick the first actual face edge for each original undirected edge.
        // UV seams thus never create a second stroke on shared geometry.
        for (size_t i = 0; i < size; ++i) {
            const size_t j = (i + 1) % size;
            const Edge ends = face[i] < face[j] ? Edge{remapped[i], remapped[j]}
                                                 : Edge{remapped[j], remapped[i]};
            const bool added = drawn.emplace(std::minmax(face[i], face[j]), ends).second;
            if (added && !logical) {
                ctx.capacity(edges.size() + 1);
                edges.append(pair(remapped[i], remapped[j]));
            }
        }
    }
    for (size_t i = 0; i < n; ++i)
        if (!used[i]) coords[i] = pair(0, 0);
    if (logical) {
        for (auto item : result["edges"].cast<py::list>()) {
            auto e = py::reinterpret_borrow<py::list>(item);
            const size_t i = static_cast<size_t>(e[0].cast<double>());
            const size_t j = static_cast<size_t>(e[1].cast<double>());
            auto it = drawn.find(std::minmax(i, j));
            if (it == drawn.end()) ctx.error("Each edge in uv must belong to a face in faces");
            const auto [a, b] = it->second;
            edges.append(i < j ? pair(a, b) : pair(b, a));
        }
    }
    result["edges"] = edges;
    result["uv"] = coords;
    return result;
}
}  // namespace vela3d::extend
