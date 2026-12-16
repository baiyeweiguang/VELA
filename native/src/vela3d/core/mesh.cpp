#include "vela3d/core/scene.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>
#include <deque>
#include <numbers>
#include <unordered_map>
#include <vector>

namespace vela3d::core {
namespace {

// Mesh coordinates and indices allow decimal strings. Share their grammar with
// the interpreter, keeping the common all-binary64 input entirely native.
struct Input {
    Context &ctx;
    py::object decimal;

    double scalar(py::handle value) {
        if (PyFloat_Check(value.ptr())) {
            const double x = PyFloat_AS_DOUBLE(value.ptr());
            if (std::abs(x) <= 1e24) return x;
        }
        if (!decimal) decimal = py::module_::import("vela.geometry").attr("scalar");
        return decimal(value, ctx.at).cast<double>();
    }

    Vec point(const py::list &row, size_t start) {
        if (start + 3 > row.size()) ctx.error("Expected 3 coordinate components", "E_3D");
        return {scalar(row[start]), scalar(row[start + 1]), scalar(row[start + 2])};
    }

    Polygon points(py::object value) {
        if (py::isinstance<py::str>(value)) {
            const Count n = py::len(value);
            ctx.charge(n, n * 32);
            value = py::module_::import("re").attr("split")(R"([\s,]+)", value.attr("strip")());
        }
        if (!py::isinstance<py::list>(value) || !py::len(value))
            ctx.error("Expected a nonempty sequence of XYZ points", "E_3D");
        auto data = py::reinterpret_borrow<py::list>(value);
        const Count n = data.size();
        ctx.charge(n, n * 112);
        Polygon vertices;
        if (!py::isinstance<py::list>(data[0])) {
            if (n % 3) ctx.error("XYZ coordinate count must be a multiple of 3", "E_3D");
            vertices.reserve(n / 3);
            for (size_t i = 0; i < n; i += 3)
                vertices.push_back(point(data, i));
        } else {
            vertices.reserve(n);
            for (size_t i = 0; i < n; ++i) {
                py::object row = data[i];
                if (py::isinstance<py::list>(row) && py::len(row) == 3)
                    vertices.push_back(point(py::reinterpret_borrow<py::list>(row), 0));
                else
                    vertices.push_back(py::module_::import("vela.geometry").attr("vector")(
                        row, ctx.at).cast<Vec>());
            }
        }
        return vertices;
    }

    Oval oval(const py::list &values) {
        if (values.size() != 4 && values.size() != 5) ctx.error("Expected a center and radius", "E_3D");
        const auto center = point(values, 0);
        const double rx = scalar(values[3]);
        const double ry = values.size() == 4 ? rx : scalar(values[4]);
        if (std::min(rx, ry) <= 0) ctx.error("Radius must be positive", "E_3D");
        return {center, {rx, 0, 0}, {0, ry, 0}};
    }

    size_t index(py::handle value, size_t count) {
        const double x = scalar(value);
        if (x < 0 || x >= static_cast<double>(count) || std::trunc(x) != x)
            ctx.error("Expected an integer from 0 to " + std::to_string(count - 1), "E_3D");
        return static_cast<size_t>(x);
    }
};

using Edge = std::pair<size_t, size_t>;

struct EdgeHash {
    size_t operator()(const Edge &edge) const noexcept {
        const auto [a, b] = edge;
        return a ^ (b + 0x9e3779b9u + (a << 6) + (a >> 2));
    }
};

Vec apply(Context &ctx, const Matrix &m, const Vec &p) {
    const auto linear = add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2]));
    const auto q = add(linear, m[3]);
    for (double x : q)
        if (!(std::abs(x) <= 1e24)) ctx.error("Transformed coordinates exceed the 3D coordinate range", "E_3D");
    return q;
}

py::tuple point_tuple(const Vec &p) {
    return py::make_tuple(p[0], p[1], p[2]);
}

py::list transformed(Context &ctx, const Matrix &m, const Polygon &vertices) {
    ctx.charge(vertices.size(), Count(vertices.size()) * 112);
    py::list result(vertices.size());
    for (size_t i = 0; i < vertices.size(); ++i)
        result[i] = point_tuple(apply(ctx, m, vertices[i]));
    return result;
}

// Repeated instances may be built by a loop or share a mutable VELA object.
// Compare actual numeric buffers to internal snapshots. No object addresses or
// hashes are trusted, and cached arrays are never returned to the VELA program.
bool same_rows(py::handle input, const py::list &frozen) {
    if (!PyList_Check(input.ptr()) || py::len(input) != frozen.size()) return false;
    for (size_t i = 0; i < frozen.size(); ++i) {
        PyObject *row = PyList_GET_ITEM(input.ptr(), i);
        PyObject *record = PyList_GET_ITEM(frozen.ptr(), i);
        if (!PyList_Check(row) || !PyTuple_CheckExact(record) ||
            PyList_GET_SIZE(row) != PyTuple_GET_SIZE(record)) return false;
        for (Py_ssize_t j = 0; j < PyList_GET_SIZE(row); ++j) {
            PyObject *x = PyList_GET_ITEM(row, j);
            PyObject *y = PyTuple_GET_ITEM(record, j);
            if (!PyFloat_CheckExact(x) || !PyLong_CheckExact(y)
                || PyFloat_AS_DOUBLE(x) != PyLong_AsDouble(y)) return false;
        }
    }
    return true;
}

struct Instance {
    Polygon local;
    Matrix matrix;
    py::list world, faces, paths;
    bool logical;
};

struct MeshCache {
    // Bounded per !space3d. Older shapes own their already-collected output.
    std::deque<Instance> entries;
    size_t hits = 0, shared = 0;

    Instance *find(size_t n, const py::object &rows, const py::dict &attrs) {
        const bool logical = attrs.contains("edges");
        for (auto &entry : entries) {
            if (entry.local.size() == n && logical == entry.logical &&
                same_rows(rows, entry.faces) && (!logical || same_rows(attrs["edges"], entry.paths)))
                return &entry;
        }
        return nullptr;
    }
};

py::tuple mesh(Context &ctx, py::list values, py::dict attrs, py::tuple matrix,
               MeshCache *cache = nullptr) {
    Input input{ctx, {}};
    auto vertices = input.points(values[0]);
    py::object rows = values[1];
    if (!py::isinstance<py::list>(rows) || !py::len(rows))
        ctx.error("mesh faces must be a nonempty array of vertex index lists", "E_3D");

    const Matrix m = matrix.cast<Matrix>();
    if (cache) {
        if (auto *hit = cache->find(vertices.size(), rows, attrs)) {
            // Replay collection charges in the same order as an uncached draw.
            for (auto row : hit->faces) ctx.charge(py::len(row), 224 * py::len(row));
            if (hit->logical) {
                attrs.attr("pop")("edges");
                ctx.charge(2 * hit->paths.size(), 160 * hit->paths.size());
            }
            ++cache->hits;
            if (vertices == hit->local && m == hit->matrix) {
                ++cache->shared;
                ctx.charge(vertices.size(), Count(vertices.size()) * 112);
            } else {
                hit->world = transformed(ctx, m, vertices);
                hit->local = std::move(vertices);
                hit->matrix = m;
            }
            return py::make_tuple(hit->world, hit->faces, hit->paths);
        }
    }

    // Never iterate the hash table for output. Each path takes the order and
    // orientation of its first appearance in faces or in the logical edges.
    const bool logical = attrs.contains("edges");
    std::unordered_map<Edge, bool, EdgeHash> edges;
    py::list faces, paths;
    std::vector<size_t> seen(vertices.size());
    std::vector<py::int_> ids;
    ids.reserve(vertices.size());
    for (size_t i = 0; i < vertices.size(); ++i) ids.emplace_back(i);
    Strip face;
    auto polygons = py::reinterpret_borrow<py::list>(rows);
    for (size_t f = 0; f < polygons.size(); ++f) {
        py::object item = polygons[f];
        if (!py::isinstance<py::list>(item) || py::len(item) < 3)
            ctx.error("Each mesh face needs at least three vertex indices", "E_3D");
        auto row = py::reinterpret_borrow<py::list>(item);
        const Count n = row.size();
        ctx.charge(n, n * 224);
        face.resize(n);
        py::tuple indices(n);
        bool duplicate = false;
        for (size_t i = 0; i < n; ++i) {
            const size_t v = input.index(row[i], vertices.size());
            face[i] = v;
            indices[i] = ids[v];
            if (seen[v] == f + 1) duplicate = true;
            seen[v] = f + 1;
        }
        // A malformed index takes precedence over a repeated one in this row.
        if (duplicate) ctx.error("A mesh face cannot repeat a vertex index", "E_3D");
        faces.append(indices);
        for (size_t k = 0; k < n; ++k) {
            const auto i = face[k], j = face[(k + 1) % n];
            if (edges.emplace(std::minmax(i, j), false).second && !logical)
                paths.append(py::make_tuple(ids[i], ids[j]));
        }
    }
    if (logical) {
        auto selected = attrs.attr("pop")("edges");
        if (!py::isinstance<py::list>(selected))
            ctx.error("mesh edges must be an array of index pairs", "E_3D");
        auto list = py::reinterpret_borrow<py::list>(selected);
        const Count n = list.size();
        ctx.charge(2 * n, 160 * n);
        for (size_t k = 0; k < n; ++k) {
            py::object item = list[k];
            if (!py::isinstance<py::list>(item) || py::len(item) != 2)
                ctx.error("Each mesh edge needs two vertex indices", "E_3D");
            auto edge = py::reinterpret_borrow<py::list>(item);
            const auto i = input.index(edge[0], vertices.size());
            const auto j = input.index(edge[1], vertices.size());
            auto found = edges.find(std::minmax(i, j));
            if (found == edges.end()) ctx.error("Each mesh edge must belong to a face in faces", "E_3D");
            if (!found->second) {
                paths.append(py::make_tuple(ids[i], ids[j]));
                found->second = true;
            }
        }
    }
    auto world = transformed(ctx, m, vertices);
    if (cache) {
        if (cache->entries.size() == 16) cache->entries.pop_back();
        cache->entries.push_front({std::move(vertices), m, world, faces, paths, logical});
    }
    return py::make_tuple(world, faces, paths);
}

}  // namespace

void bind_mesh_cache(py::module_ &m) {
    py::class_<MeshCache>(m, "MeshCache")
        .def(py::init<>())
        .def_readonly("hits", &MeshCache::hits)
        .def_readonly("shared", &MeshCache::shared)
        .def("collect", [](MeshCache &cache, py::object vm, Py_ssize_t at,
                           py::list values, py::dict attrs, py::tuple matrix) {
            Context ctx{vm, at};
            if (values.size() != 2) ctx.error("mesh requires vertices and faces", "E_3D");
            return mesh(ctx, values, attrs, matrix, &cache);
        });
}

py::tuple oval_axes(Context &ctx, py::list values, py::tuple matrix) {
    Input input{ctx, {}};
    const auto oval = input.oval(values);
    const auto m = matrix.cast<Matrix>();
    const auto center = apply(ctx, m, oval.center);
    const auto a = mul(m[0], oval.a[0]), b = mul(m[1], oval.b[1]);
    for (size_t i = 0; i < 3; ++i)
        if (!(std::abs(center[i]) + norm(a[i], b[i]) <= 1e24))
            ctx.error("Transformed coordinates exceed the 3D coordinate range", "E_3D");
    return py::make_tuple(point_tuple(center), point_tuple(a), point_tuple(b));
}

py::tuple geometry(Context &ctx, std::string_view kind, py::list values, py::dict attrs,
                   py::tuple matrix) {
    // The compiler binds positional and named fields before this call.
    // Guard the private extension entry point as well.
    if (kind == "mesh") {
        if (values.size() != 2) ctx.error("mesh requires vertices and faces", "E_3D");
        return mesh(ctx, values, attrs, matrix);
    }
    Input input{ctx, {}};
    Polygon vertices;
    py::list faces, paths;
    if (kind == "polygon" || kind == "polyline") {
        if (values.size() != 1) ctx.error("Expected a nonempty sequence of XYZ points", "E_3D");
        vertices = input.points(values[0]);
        if (kind == "polyline") {
            if (vertices.size() < 2) ctx.error("A polyline needs at least two vertices", "E_3D");
        } else {
            vertices.erase(std::unique(vertices.begin(), vertices.end()), vertices.end());
            if (vertices.front() == vertices.back()) vertices.pop_back();
            if (vertices.size() < 3) ctx.error("A face needs at least three vertices", "E_3D");
        }
    } else if (kind == "point" || kind == "text" || kind == "line") {
        vertices.push_back(input.point(values, 0));
        if (kind == "line") vertices.push_back(input.point(values, 3));
    } else if (kind == "plane" || kind == "rect") {
        if (values.size() != 5) ctx.error("Expected 5 coordinate components", "E_3D");
        const auto [x, y, z] = input.point(values, 0);
        const double w = input.scalar(values[3]), h = input.scalar(values[4]);
        if (std::min(w, h) <= 0) ctx.error("Rectangle width and height must be positive", "E_3D");
        vertices = {{x, y, z}, {x + w, y, z}, {x + w, y + h, z}, {x, y + h, z}};
    } else if (kind == "circle" || kind == "ellipse") {
        if (values.size() != (kind == "circle" ? 4 : 5)) ctx.error("Expected a center and radius", "E_3D");
        if (!attrs.contains("segments")) ctx.error("Missing segments", "E_3D");
        const auto oval = input.oval(values);
        const auto [x, y, z] = oval.center;
        const double count = input.scalar(attrs.attr("pop")("segments"));
        if (count < 3 || count > 4096 || std::trunc(count) != count)
            ctx.error("Expected an integer from 3 to 4096", "E_3D");
        const auto n = static_cast<size_t>(count);
        ctx.charge(n, n * 128);
        vertices.reserve(n);
        for (size_t i = 0; i < n; ++i) {
            const auto [s, c] = trig(2 * std::numbers::pi * i / n);
            vertices.push_back({x + oval.a[0] * c, y + oval.b[1] * s, z});
        }
    } else {
        ctx.error("Unsupported 3D primitive " + std::string(kind), "E_3D");
    }

    if (vertices.size() > 1) {
        const bool closed = kind != "polyline" && kind != "line";
        const size_t n = vertices.size();
        py::tuple path(n + closed);
        py::tuple ring(closed ? n : 0);
        for (size_t i = 0; i < n; ++i) {
            py::int_ index(i);
            path[i] = index;
            if (closed) ring[i] = index;
        }
        if (closed) {
            path[n] = py::int_(0);
            faces.append(ring);
        }
        paths.append(path);
    }
    return py::make_tuple(transformed(ctx, matrix.cast<Matrix>(), vertices), faces, paths);
}

}  // namespace vela3d::core
