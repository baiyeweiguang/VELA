#include "vela3d/extend/model.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <initializer_list>
#include <numbers>
#include <vector>

namespace vela3d::extend {
using core::Count;
using core::Vec;
using core::trig;
using core::xyz;

namespace {

using Profile = std::vector<std::array<double, 2>>;
constexpr double tau = 2 * std::numbers::pi;

py::dict mesh(const py::list &vertices, const py::list &faces) {
    py::dict result;
    result["vertices"] = vertices;
    result["faces"] = faces;
    return result;
}

py::dict polyhedron(Context &ctx, std::initializer_list<Vec> points,
                    std::initializer_list<std::initializer_list<double>> polygons) {
    ctx.reserve(points.size(), polygons.size());
    py::list vertices, faces;
    for (const auto &point : points) vertices.append(xyz(point));
    for (const auto &polygon : polygons) {
        py::list face;
        for (double index : polygon) face.append(index);
        faces.append(face);
    }
    return mesh(vertices, faces);
}

// Each row follows the profile at a fixed angle. Reuse its boxed indices in
// adjacent faces and keep only the first and two working rows for the seam.
using Row = std::vector<py::float_>;

py::list face(std::initializer_list<py::handle> indices) {
    py::list result(indices.size());
    size_t i = 0;
    for (auto index : indices) result[i++] = index;
    return result;
}

py::dict revolve(Context &ctx, const Profile &profile, int n,
                 bool closed = false, bool caps = false) {
    const size_t m = profile.size();
    const Count poles = std::count_if(profile.begin(), profile.end(),
                                     [](const auto &p) { return p[0] == 0; });
    const size_t strips = closed ? m : m - 1;
    const bool bottom = caps && profile.front()[0] > 0;
    const bool top = caps && profile.back()[0] > 0;
    ctx.reserve((m - poles) * n + poles, Count(strips) * n + bottom + top);
    const Count extra = m + n * (bottom + top);
    ctx.charge(extra, 32 * extra);

    py::list vertices, faces, lower, upper;
    auto connect = [&](const Row &a, const Row &b) {
        for (size_t j = 0; j < strips; ++j) {
            const size_t k = j + 1 == m ? 0 : j + 1;
            if (profile[j][0] == 0)
                faces.append(face({a[j], a[k], b[k]}));
            else if (profile[k][0] == 0)
                faces.append(face({a[j], a[k], b[j]}));
            else
                faces.append(face({a[j], a[k], b[k], b[j]}));
        }
    };

    Row first, previous, row;
    previous.reserve(m);
    row.reserve(m);
    for (int i = 0; i < n; ++i) {
        ctx.charge();
        const auto [sine, cosine] = trig(tau * i / n);
        row.clear();
        for (size_t j = 0; j < m; ++j) {
            const auto [r, y] = profile[j];
            if (i && r == 0) {
                row.push_back(first[j]);
            } else {
                row.emplace_back(static_cast<double>(vertices.size()));
                vertices.append(xyz({r * cosine, y, r * sine}));
            }
        }
        if (i) connect(previous, row);
        else first = row;
        if (bottom) lower.append(row.front());
        if (top) upper.append(row.back());
        previous.swap(row);
    }
    connect(previous, first);
    if (bottom) faces.append(lower);
    if (top) {
        if (PyList_Reverse(upper.ptr()) < 0) throw py::error_already_set();
        faces.append(upper);
    }
    return mesh(vertices, faces);
}

py::dict lathe(Context &ctx, py::handle values, int n) {
    if (!py::isinstance<py::list>(values) || py::len(values) < 2)
        ctx.error("Expected at least two 2D points");
    const Count m = py::len(values);
    ctx.capacity(n * (m - 1));
    ctx.charge(4 * m, 128 * m);
    Profile profile;
    profile.reserve(m);
    for (auto point : values) profile.push_back(ctx.point2(point));
    const bool closed = profile.front() == profile.back();
    if (closed) {
        profile.pop_back();
        if (profile.size() < 3 || std::all_of(profile.begin(), profile.end(), [&](const auto &p) {
                return p == profile[0] || p == profile[1];
            }))
            ctx.error("A closed contour or path needs at least three points");
    }
    for (size_t i = 0; i < profile.size(); ++i) {
        const auto &p = profile[i];
        if (p[0] < 0) ctx.error("lathe radius cannot be negative");
        if (i || closed) {
            const auto &prev = i ? profile[i - 1] : profile.back();
            if (p == prev || (p[0] == 0 && prev[0] == 0))
                ctx.error("Adjacent lathe profile points cannot coincide or both lie on the rotation axis");
        }
    }
    return revolve(ctx, profile, n, closed);
}

}  // namespace

py::object solids(Context &ctx, std::string_view name, py::list args) {
    auto length = [&](size_t i, double fallback) {
        return ctx.missing(args, i) ? fallback : ctx.positive(args[i]);
    };
    auto segments = [&](size_t i, int fallback, int minimum = 3) {
        return ctx.missing(args, i) ? fallback : ctx.segments(args[i], minimum);
    };
    if (name == "lathe") {
        ctx.arity(args, name, 1, 2);
        return lathe(ctx, args[0], segments(1, 32));
    }
    if (name == "icosahedron") {
        ctx.arity(args, name, 0, 1);
        const double s = length(0, 2) / 2;
        const double t = s * ((1 + std::sqrt(5.0)) / 2);
        return polyhedron(ctx, {
            {-s, t, 0}, {s, t, 0}, {-s, -t, 0}, {s, -t, 0},
            {0, -s, t}, {0, s, t}, {0, -s, -t}, {0, s, -t},
            {t, 0, -s}, {t, 0, s}, {-t, 0, -s}, {-t, 0, s},
        }, {
            {0, 11, 5}, {0, 5, 1}, {0, 1, 7}, {0, 7, 10}, {0, 10, 11},
            {1, 5, 9}, {5, 11, 4}, {11, 10, 2}, {10, 7, 6}, {7, 1, 8},
            {3, 9, 4}, {3, 4, 2}, {3, 2, 6}, {3, 6, 8}, {3, 8, 9},
            {4, 9, 5}, {2, 4, 11}, {6, 2, 10}, {8, 6, 7}, {9, 8, 1},
        });
    }
    ctx.arity(args, name, 0, name == "torus" ? 4 : 3);
    const double r = length(0, 1);
    if (name == "box") {
        const double x = r / 2;
        const double y = length(1, r) / 2;
        const double z = length(2, r) / 2;
        return polyhedron(ctx, {
            {-x, -y, -z}, {x, -y, -z}, {x, y, -z}, {-x, y, -z},
            {-x, -y, z}, {x, -y, z}, {x, y, z}, {-x, y, z},
        }, {
            {0, 3, 2, 1}, {4, 5, 6, 7}, {0, 1, 5, 4},
            {1, 2, 6, 5}, {2, 3, 7, 6}, {3, 0, 4, 7},
        });
    }
    if (name == "cone" || name == "cylinder") {
        const double y = length(1, 1) / 2;
        const int n = segments(2, 24);
        return revolve(ctx, {{r, -y}, {name == "cone" ? 0.0 : r, y}}, n, false, true);
    }
    if (name == "sphere") {
        const int n = segments(1, 24);
        const int m = segments(2, 12, 2);
        ctx.charge(8 * m, 128 * m);
        Profile profile;
        profile.reserve(m + 1);
        profile.push_back({0, -r});
        for (int j = 1; j < m; ++j) {
            const auto [sine, cosine] = trig(std::numbers::pi * j / m - std::numbers::pi / 2);
            profile.push_back({r * cosine, r * sine});
        }
        profile.push_back({0, r});
        return revolve(ctx, profile, n);
    }
    if (name == "torus") {
        const double tube = length(1, 0.25);
        const int n = segments(2, 36);
        const int m = segments(3, 16);
        if (tube >= r) ctx.error("The torus tube radius must be smaller than the major radius");
        ctx.number(py::float_(r + tube));
        ctx.charge(8 * m, 128 * m);
        Profile profile;
        profile.reserve(m);
        for (int j = 0; j < m; ++j) {
            const auto [sine, cosine] = trig(tau * j / m);
            profile.push_back({r + tube * cosine, tube * sine});
        }
        return revolve(ctx, profile, n, true);
    }
    ctx.error("Unknown 3D primitive");
}
}  // namespace vela3d::extend
