#include "vela3d/extend/model.hpp"
#include "vela3d/core/scene.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>
#include <limits>
#include <map>
#include <set>

namespace vela3d::extend {
using core::Count;
using core::Matrix;
using core::Strip;
using core::Vec;
using core::add;
using core::dot;
using core::face_normal;
using core::mul;
using core::sub;
using core::xyz;

namespace {

// Keep Python lists at the API boundary. A single-face query reads only its
// own indices, so mapping faceNormal over a mesh remains linear in its size.
struct Geometry {
    py::list vertices, faces;
    py::object edges, uv, groups;

    Geometry(const Context &ctx, py::handle value) {
        if (!PyDict_Check(value.ptr())) ctx.error("Expected a geometry object with vertices and faces");
        const auto g = py::reinterpret_borrow<py::dict>(value);
        auto field = [&](const char *key, bool required) -> py::object {
            if (!required && !g.contains(key)) return py::none();
            if (!g.contains(key) || !PyList_Check(g[key].ptr()) || (required && !py::len(g[key])))
                ctx.error(std::string(key) + (required ? " must be a nonempty array" : " must be an array"));
            return g[key];
        };
        vertices = field("vertices", true);
        faces = field("faces", true);
        edges = field("edges", false);
        uv = field("uv", false);
        groups = field("groups", false);
        if (!uv.is_none() && py::len(uv) != vertices.size())
            ctx.error("uv count must match the vertex count");
        if (!groups.is_none() && py::len(groups) != faces.size())
            ctx.error("groups count must match the face count");
    }
};

size_t index(const Context &ctx, py::handle value, size_t count, const char *name) {
    const double x = ctx.number(value);
    if (x < 0 || x >= static_cast<double>(count) || std::trunc(x) != x)
        ctx.error(std::string(name) + " must be a nonnegative integer index within range");
    return static_cast<size_t>(x);
}

void read_face(const Context &ctx, const Geometry &g, size_t i, Strip &face) {
    py::object row = g.faces[i];
    if (!PyList_Check(row.ptr()) || py::len(row) < 3)
        ctx.error("Each face needs at least three vertex indices");
    const Count n = py::len(row);
    ctx.charge(5 * n, 128 * n);
    face.clear();
    std::set<size_t> seen;
    for (auto value : py::reinterpret_borrow<py::list>(row)) {
        const size_t id = index(ctx, value, g.vertices.size(), "faces");
        if (!seen.insert(id).second) ctx.error("A face cannot repeat a vertex index");
        face.push_back(id);
    }
}

Vec apply_matrix(const Context &ctx, const Matrix &m, const Vec &p) {
    const Vec result = add(add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2])), m[3]);
    for (double x : result)
        if (!(std::abs(x) <= 1e24)) ctx.error("Transformed coordinates exceed the 3D coordinate range", "E_3D");
    return result;
}

struct Output {
    py::list vertices, faces, edges, uv, groups;
    bool with_edges, with_uv, with_groups;
    size_t next_group = 0;

    Output(bool use_edges, bool use_uv, bool use_groups)
        : with_edges(use_edges), with_uv(use_uv), with_groups(use_groups) {}

    void append(const Context &ctx, const Geometry &g, const Matrix *matrix, bool join) {
        const Count offset = vertices.size(), nv = g.vertices.size(), nf = g.faces.size();
        ctx.capacity(std::max(offset + nv, faces.size() + nf));
        ctx.reserve(nv, nf);
        if (with_groups) ctx.charge(nf, 96 * nf);
        if (with_uv) ctx.charge(3 * nv, 160 * nv);
        if (matrix) ctx.charge(12 * nv);
        for (size_t i = 0; i < nv; ++i) {
            const auto p = ctx.point(g.vertices[i]);
            vertices.append(xyz(matrix ? apply_matrix(ctx, *matrix, p) : p));
            if (with_uv) {
                const auto [u, v] = ctx.point2(g.uv[py::int_(i)]);
                if (u < 0 || u > 1 || v < 0 || v > 1) ctx.error("uv coordinates must be in [0,1]");
                py::list pair(2);
                pair[0] = u;
                pair[1] = v;
                uv.append(pair);
            }
        }

        auto add_edge = [&](size_t a, size_t b) {
            ctx.capacity(edges.size() + 1);
            ctx.charge(3, 160);
            py::list pair(2);
            pair[0] = static_cast<double>(offset + a);
            pair[1] = static_cast<double>(offset + b);
            edges.append(pair);
        };

        // Local labels never alias labels in another piece. Number groups in
        // first-face order, independent of sparse material indices or hash order.
        std::map<double, size_t> labels;
        std::set<std::pair<size_t, size_t>> topology;
        Strip face;
        for (size_t i = 0; i < nf; ++i) {
            read_face(ctx, g, i, face);
            py::list shifted(face.size());
            for (size_t j = 0; j < face.size(); ++j) {
                const size_t a = face[j], b = face[(j + 1) % face.size()];
                shifted[j] = static_cast<double>(offset + a);
                if (with_edges && topology.insert(std::minmax(a, b)).second && g.edges.is_none())
                    add_edge(a, b);
            }
            faces.append(shifted);
            if (with_groups) {
                double id = g.groups.is_none() ? 0 : ctx.number(g.groups[py::int_(i)]);
                if (id < 0 || id > 9007199254740991.0 || std::trunc(id) != id)
                    ctx.error("groups indices must be nonnegative safe integers");
                if (join) {
                    auto [entry, fresh] = labels.try_emplace(id, next_group);
                    if (fresh) ++next_group;
                    id = static_cast<double>(entry->second);
                }
                groups.append(id);
            }
        }
        if (!g.edges.is_none()) {
            for (auto row : g.edges) {
                if (!PyList_Check(row.ptr()) || py::len(row) != 2)
                    ctx.error("Each edge needs two vertex indices");
                auto pair = py::reinterpret_borrow<py::list>(row);
                const auto a = index(ctx, pair[0], nv, "edges");
                const auto b = index(ctx, pair[1], nv, "edges");
                if (!topology.contains(std::minmax(a, b))) ctx.error("Each edge must belong to a face in faces");
                add_edge(a, b);
            }
        }
    }

    py::dict result() const {
        py::dict g;
        g["vertices"] = vertices;
        g["faces"] = faces;
        if (with_edges) g["edges"] = edges;
        if (with_uv) g["uv"] = uv;
        if (with_groups) g["groups"] = groups;
        return g;
    }
};

py::dict copy(const Context &ctx, py::handle input, const Matrix *matrix) {
    const Geometry g(ctx, input);
    Output out{!g.edges.is_none(), !g.uv.is_none(), !g.groups.is_none()};
    out.append(ctx, g, matrix, false);
    return out.result();
}

py::dict join(const Context &ctx, py::handle pieces) {
    if (!PyList_Check(pieces.ptr()) || !py::len(pieces)) ctx.error("join expects a nonempty array of geometry objects");
    const Count count = py::len(pieces);
    ctx.charge(count, 128 * count);
    std::vector<Geometry> parts;
    parts.reserve(count);
    bool edges = false;
    for (auto value : py::reinterpret_borrow<py::list>(pieces)) {
        const auto &g = parts.emplace_back(ctx, value);
        if (g.uv.is_none() != parts.front().uv.is_none()) ctx.error("All geometries passed to join must either include uv or omit it");
        edges = edges || !g.edges.is_none();
    }
    Output out{edges, !parts.front().uv.is_none(), true};
    for (const auto &g : parts) out.append(ctx, g, nullptr, true);
    return out.result();
}

struct Face {
    Strip indices;
    Polygon points, edges;

    Vec normal(const Context &ctx, const Geometry &g, size_t i) {
        read_face(ctx, g, i, indices);
        points.clear();
        for (size_t id : indices) points.push_back(ctx.point(g.vertices[id]));
        return face_normal(ctx, points, edges);
    }
};

// Project along the ray onto its dominant coordinate plane. All directed
// edges of a convex face must put the ray on the same side. Boundary points
// count as hits for both incident faces, without back-face culling.
struct Ray {
    Vec origin, direction;
    size_t x, y, z;
    double sx, sy;

    Ray(Vec start, Vec unit) : origin(start), direction(unit) {
        z = 0;
        for (size_t i = 1; i < 3; ++i)
            if (std::abs(unit[i]) > std::abs(unit[z])) z = i;
        x = (z + 1) % 3;
        y = (z + 2) % 3;
        sx = unit[x] / unit[z];
        sy = unit[y] / unit[z];
    }

    std::pair<double, double> project(const Vec &p) const {
        const Vec v = sub(p, origin);
        return {v[x] - sx * v[z], v[y] - sy * v[z]};
    }

    bool inside(const Polygon &points) const {
        auto [a, b] = project(points.back());
        bool positive = false, negative = false;
        for (const auto &p : points) {
            const auto [c, d] = project(p);
            const double left = a * d, right = b * c;
            const double tol = 8 * std::numeric_limits<double>::epsilon() *
                               (std::abs(left) + std::abs(right));
            positive |= left - right > tol;
            negative |= left - right < -tol;
            if (positive && negative) return false;
            a = c;
            b = d;
        }
        return true;
    }
};

py::object raycast(const Context &ctx, const Geometry &g, py::list args) {
    const Vec start = ctx.point(args[1]);
    const Ray ray(start, ctx.unit(ctx.point(args[2])));
    ctx.charge(24, 256);
    Face face;
    Vec normal;
    double distance = std::numeric_limits<double>::infinity();
    size_t index = 0;
    for (size_t i = 0; i < g.faces.size(); ++i) {
        const Vec n = face.normal(ctx, g, i);
        ctx.charge(24 * Count(face.points.size()));
        const double denominator = dot(n, ray.direction);
        if (denominator == 0) continue;
        const double t = dot(n, sub(face.points.front(), start)) / denominator;
        if (t >= 0 && t < distance && ray.inside(face.points)) {
            normal = n;
            distance = t;
            index = i;
        }
    }
    if (!std::isfinite(distance)) return py::none();
    ctx.capacity(4, 6);
    ctx.charge(9, 480);
    py::dict hit;
    hit["point"] = xyz(add(start, mul(ray.direction, distance)));
    hit["distance"] = distance;
    hit["normal"] = xyz(normal);
    hit["faceIndex"] = static_cast<double>(index);
    return hit;
}

}  // namespace

py::dict copy_geometry(const Context &ctx, py::handle input) {
    return copy(ctx, input, nullptr);
}

py::object operations(const Context &ctx, std::string_view name, py::list args) {
    ctx.arity(args, name, name == "join" ? 1 : name == "raycast" ? 3 : 2);
    if (name == "join") return join(ctx, args[0]);
    if (name == "transform") {
        py::object value = args[1];
        if (!PyList_Check(value.ptr()) &&
            py::isinstance(value, py::module_::import("vela.matrix").attr("Matrix")))
            value = value.attr("values");
        if (!PyList_Check(value.ptr()) && !PyTuple_Check(value.ptr()))
            ctx.error("transform expects a 3D affine matrix or an array of 16 numbers");
        ctx.charge(16, 320);
        Context local = ctx;
        const Matrix m = transform_value(local, value).cast<Matrix>();
        return copy(ctx, args[0], &m);
    }
    const Geometry g(ctx, args[0]);
    if (name == "faceNormal") {
        const size_t i = index(ctx, args[1], g.faces.size(), "faceIndex");
        ctx.capacity(3, 3);
        return xyz(Face{}.normal(ctx, g, i));
    }
    if (name == "raycast") return raycast(ctx, g, args);
    ctx.error("Unknown 3D geometry operation");
}

}  // namespace vela3d::extend
