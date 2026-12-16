#include "vela3d/core/scene.hpp"
#include "vela3d/core/paths.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <bit>
#include <cmath>
#include <limits>
#include <map>
#include <numeric>
#include <tuple>
#include <vector>

namespace vela3d::core {
namespace {

struct Components {
    Strip parents;
    explicit Components(size_t n) : parents(n) {
        std::iota(parents.begin(), parents.end(), size_t{0});
    }
    size_t find(size_t i) {
        while (parents[i] != i) {
            parents[i] = parents[parents[i]];
            i = parents[i];
        }
        return i;
    }
    void link(size_t i, size_t j) {
        const auto a = find(i), b = find(j);
        parents[std::max(a, b)] = std::min(a, b);
    }
};

// Budget checks and cancellation must see groups in first-occurrence order,
// regardless of the order used by the lookup table.
template<class Key, class Value>
struct Buckets {
    std::map<Key, size_t> index;
    std::vector<std::vector<Value>> groups;
    std::vector<Value> &operator[](Key key) {
        auto [it, added] = index.try_emplace(std::move(key), groups.size());
        if (added) groups.emplace_back();
        return groups[it->second];
    }
};

struct Box {
    Vec lo{}, hi{};
    bool empty = true;
    void include(const Vec &p) {
        if (empty) {
            lo = hi = p;
            empty = false;
        } else {
            for (size_t j = 0; j < 3; ++j) {
                lo[j] = std::min(lo[j], p[j]);
                hi[j] = std::max(hi[j], p[j]);
            }
        }
    }
    void pad(double d) {
        for (size_t j = 0; j < 3; ++j) {
            lo[j] -= d;
            hi[j] += d;
        }
    }
    bool overlaps(const Box &b) const {
        for (size_t j = 0; j < 3; ++j)
            if (lo[j] > b.hi[j] || b.lo[j] > hi[j]) return false;
        return true;
    }
};

Polygon points(const py::object &shape) {
    auto vertices = shape.attr("vertices").cast<Polygon>();
    // NaNs invalidate the strict ordering required by the map and sweep.
    for (const auto &p : vertices)
        for (double x : p)
            if (!(std::abs(x) <= 1e24)) throw py::value_error("invalid assembly coordinate");
    return vertices;
}

const Vec &vertex(const Polygon &points, size_t i) {
    if (i >= points.size()) throw py::value_error("invalid assembly vertex index");
    return points[i];
}

py::object face_islands(py::object vm, py::object shape) {
    Context ctx{vm, shape.attr("at").cast<Py_ssize_t>()};
    const auto vertices = points(shape);
    const py::list faces = shape.attr("faces");
    const size_t n = faces.size();
    Components parts(n);
    std::map<Vec, size_t> seen;
    std::vector<Box> boxes(n);
    for (size_t j = 0; j < n; ++j) {
        const auto face = faces[j].cast<py::tuple>()[0].cast<Strip>();
        if (face.empty()) throw py::value_error("empty assembly face");
        for (size_t v : face) {
            const auto &p = vertex(vertices, v);
            parts.link(j, seen.try_emplace(p, j).first->second);
            boxes[j].include(p);
        }
    }
    // Merge bounds only after all vertex links are known; a late bridge may
    // have joined two previously independent groups.
    Strip roots, active;
    for (size_t j = 0; j < n; ++j) {
        const size_t root = parts.find(j);
        if (root == j) roots.push_back(j);
        else {
            boxes[root].include(boxes[j].lo);
            boxes[root].include(boxes[j].hi);
        }
    }
    if (roots.size() < 2) return py::none();
    for (auto j : roots) boxes[j].pad(1e-9);
    std::stable_sort(roots.begin(), roots.end(), [&](size_t i, size_t j) {
        return boxes[i].lo[0] < boxes[j].lo[0];
    });
    for (auto j : roots) {
        ctx.charge(1 + active.size());
        std::erase_if(active, [&](size_t k) { return boxes[k].hi[0] < boxes[j].lo[0]; });
        for (auto k : active)
            if (boxes[k].overlaps(boxes[j])) parts.link(k, j);
        active.push_back(j);
    }
    for (size_t j = 0; j < n; ++j) parts.parents[j] = parts.find(j);
    if (std::all_of(parts.parents.begin(), parts.parents.end(), [](size_t j) { return !j; }))
        return py::none();
    return py::cast(parts.parents);
}

using Homogeneous = std::array<double, 16>;
using Track = std::vector<Homogeneous>;

Homogeneous homogeneous(const Matrix &m) {
    Homogeneous result{};
    for (size_t col = 0; col < 4; ++col)
        for (size_t row = 0; row < 3; ++row)
            result[4 * col + row] = m[col][row];
    result[15] = 1;
    return result;
}

// For A = [x y z p], the rows of the inverse linear part are
// (y cross z), (z cross x), (x cross y), divided by the determinant.
// Lift all entries to one binary denominator. Use CPython's integer C API
// for exact products, including subnormals. Only the final ratios round.
bool inverse_pose(const Matrix &first, Homogeneous &out) {
    using Column = std::array<py::object, 3>;
    std::array<Column, 4> a;
    int shift = 0;
    for (const auto &col : first) {
        for (double v : col) {
            if (!std::isfinite(v)) return false;
            if (v != 0) shift = std::max(shift, 52 - std::ilogb(v));
        }
    }
    auto scaled = [](std::int64_t n, int bits) {
        if (!n) return py::object(py::int_(0));
        auto *value = PyNumber_Lshift(py::int_(n).ptr(), py::int_(bits).ptr());
        if (!value) throw py::error_already_set();
        return py::reinterpret_steal<py::object>(value);
    };
    for (size_t j = 0; j < 4; ++j) {
        for (size_t k = 0; k < 3; ++k) {
            const double v = first[j][k];
            const int e = v == 0 ? 0 : std::ilogb(v) - 52;
            a[j][k] = scaled(static_cast<std::int64_t>(std::ldexp(v, -e)), shift + e);
        }
    }
    const auto scale = scaled(1, shift);
    py::object det;
    for (size_t r = 0; r < 3; ++r) {
        const auto &b = a[(r + 1) % 3], &c = a[(r + 2) % 3];
        Column row;
        for (size_t j = 0; j < 3; ++j) {
            const auto u = (j + 1) % 3, v = (j + 2) % 3;
            row[j] = b[u] * c[v] - b[v] * c[u];
        }
        auto dot_row = [&](const Column &p) {
            return row[0] * p[0] + row[1] * p[1] + row[2] * p[2];
        };
        if (r == 0) {
            det = dot_row(a[0]);
            if (!py::bool_(det)) return false;
        }
        for (size_t j = 0; j < 4; ++j) {
            auto n = j == 3 ? -dot_row(a[3]) : row[j] * scale;
            try {
                out[j * 4 + r] = (n / det).cast<double>();
            } catch (const py::error_already_set &e) {
                if (!e.matches(PyExc_OverflowError)) throw;
                return false;
            }
        }
    }
    out[15] = 1;
    return true;
}

struct Motions {
    std::map<PyObject *, size_t> seen;
    std::map<Track, size_t> signatures;

    size_t id(Context &ctx, const py::tuple &poses) {
        if (poses.empty()) return 0;
        // Zero is stationary. An uninvertible track only matches itself.
        auto [it, added] = seen.try_emplace(poses.ptr(), seen.size() + 1);
        if (!added) return it->second;
        ctx.charge(32 * poses.size(), 768 * poses.size());
        Homogeneous inverse{};
        if (!inverse_pose(poses[0].cast<Matrix>(), inverse)) return it->second;
        Track signature;
        signature.reserve(poses.size() - 1);
        for (size_t i = 1; i < poses.size(); ++i) {
            const auto a = homogeneous(poses[i].cast<Matrix>());
            Homogeneous relative;
            for (size_t c = 0; c < 16; c += 4) {
                for (size_t r = 0; r < 4; ++r) {
                    const double x = a[r] * inverse[c] + a[r+4] * inverse[c+1] +
                                     a[r+8] * inverse[c+2] + a[r+12] * inverse[c+3];
                    if (!std::isfinite(x)) return it->second;
                    relative[c+r] = round_decimal(x, 10);
                }
            }
            signature.push_back(relative);
        }
        it->second = signatures.try_emplace(std::move(signature), it->second).first->second;
        return it->second;
    }
};

Vec rounded(Vec p) {
    for (auto &x : p) x = round_decimal(x, 9);
    return p;
}

size_t longest(const Vec &v) {
    size_t axis = 0;
    for (size_t k = 1; k < 3; ++k)
        if (std::abs(v[k]) > std::abs(v[axis])) axis = k;
    return axis;
}

double distance(const Vec &a, const Vec &b) {
    const auto d = sub(a, b);
    return norm(d[0], d[1], d[2]);
}

using LineKey = std::tuple<size_t, size_t, Vec, Vec>;
using Span = std::tuple<double, double, size_t>;
using Lines = Buckets<LineKey, Span>;

void support(Lines &lines, size_t motion, size_t owner, const Vec &a, const Vec &b) {
    const auto d = sub(b, a);
    const auto axis = longest(d);
    if (std::abs(d[axis]) <= 1e-10) return;
    Vec direction;
    for (size_t k = 0; k < 3; ++k) direction[k] = d[k] / d[axis];
    const auto origin = sub(a, mul(direction, a[axis]));
    lines[{motion, axis, rounded(direction), rounded(origin)}].emplace_back(
        std::min(a[axis], b[axis]), std::max(a[axis], b[axis]), owner);
}

struct Contact {
    Vec p;
    double radius;
    size_t owner;
};

struct Item {
    Py_ssize_t at{};
    bool painted{}, self{};
    Box box;
    std::vector<Contact> ends;
};

void sort_cost(Context &ctx, Count n) { ctx.charge(n * std::bit_width(n)); }

void nearby(Context &ctx, Components &parts, const std::vector<Item> &items,
            std::vector<Contact> &points) {
    if (points.size() < 2) return;
    sort_cost(ctx, points.size());
    Box box;
    double reach = 0;
    for (const auto &contact : points) {
        box.include(contact.p);
        reach = std::max(reach, contact.radius);
    }
    const size_t axis = longest(sub(box.hi, box.lo));
    std::stable_sort(points.begin(), points.end(), [axis](const Contact &a, const Contact &b) {
        return a.p[axis] < b.p[axis];
    });
    for (size_t k = 0; k < points.size(); ++k) {
        const auto &[a, w, i] = points[k];
        for (size_t j = k + 1; j < points.size(); ++j) {
            const auto &[b, r, other] = points[j];
            if (b[axis] - a[axis] > w + reach) break;
            Context{ctx.vm, items[i].at}.charge();
            if (distance(a, b) <= w + r) parts.link(i, other);
        }
    }
}

void attach(Context &ctx, Components &parts, const std::vector<Item> &items, Strip &ids) {
    std::vector<Contact> points;
    Strip solids, active;
    for (auto i : ids) {
        points.insert(points.end(), items[i].ends.begin(), items[i].ends.end());
        if (items[i].painted) solids.push_back(i);
    }
    nearby(ctx, parts, items, points);
    if (solids.empty()) return;
    sort_cost(ctx, ids.size());
    auto before = [&](size_t i, size_t j) { return items[i].box.lo[0] < items[j].box.lo[0]; };
    std::stable_sort(solids.begin(), solids.end(), before);
    std::stable_sort(ids.begin(), ids.end(), before);
    size_t next = 0;
    for (auto i : ids) {
        const auto &box = items[i].box;
        while (next < solids.size() && items[solids[next]].box.lo[0] <= box.hi[0])
            active.push_back(solids[next++]);
        Context{ctx.vm, items[i].at}.charge(1 + active.size());
        std::erase_if(active, [&](size_t j) { return items[j].box.hi[0] < box.lo[0]; });
        for (auto j : active)
            if (i != j && box.overlaps(items[j].box)) parts.link(i, j);
    }
}

double width(const py::object &shape) {
    const py::dict style = shape.attr("style");
    if (!style.contains("stroke-width")) return 1.0;
    auto text = style["stroke-width"].attr("removesuffix")("px");
    auto value = py::reinterpret_steal<py::object>(PyFloat_FromString(text.ptr()));
    if (!value) {
        if (!PyErr_ExceptionMatches(PyExc_ValueError)) throw py::error_already_set();
        PyErr_Clear();
        return 1.0;
    }
    const auto w = PyFloat_AS_DOUBLE(value.ptr());
    return std::isfinite(w) && w >= 0 ? w : 1.0;
}

py::dict assembly_links(py::object vm, py::object scene, const py::set &pinned) {
    Context ctx{vm, scene.attr("at").cast<Py_ssize_t>()};
    const py::list shapes = scene.attr("shapes");
    const auto camera = scene.attr("camera"), lens = scene.attr("lens");
    const double dist = lens.attr("ortho").cast<bool>() ? 1 :
        distance(camera.attr("eye").cast<Vec>(), camera.attr("target").cast<Vec>());
    const double unit = dist / std::max(lens.attr("fx").cast<double>(), lens.attr("fy").cast<double>());

    const size_t n = shapes.size();
    Components parts(n);
    std::vector<Item> items(n);
    Motions motions;
    std::map<PyObject *, size_t> parents;
    Lines lines;
    Buckets<std::pair<size_t, Polygon>, Contact> offsets;
    Buckets<std::pair<size_t, std::uintptr_t>, size_t> scopes;
    for (size_t i = 0; i < n; ++i) {
        if (pinned.contains(i)) continue;
        const py::object shape = shapes[i];
        auto &item = items[i];
        item.at = shape.attr("at").cast<Py_ssize_t>();
        Context local{vm, item.at};
        const py::object track = shape.attr("motion"), parent = shape.attr("motion_group");
        const size_t motion = track.is_none() ? 0 : motions.id(local, track.cast<py::tuple>());
        if (!parent.is_none()) parts.link(i, parents.try_emplace(parent.ptr(), i).first->second);
        const py::list faces = shape.attr("faces"), paths = shape.attr("paths");
        if (!shape.attr("oval").is_none() || (faces.empty() && paths.empty())) continue;
        auto vertices = points(shape);
        if (vertices.empty()) throw py::value_error("empty assembly geometry");
        if (motion) {
            const auto m = track.cast<py::tuple>()[0].cast<Matrix>();
            for (auto &p : vertices) {
                p = add(add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2])), m[3]);
                for (double x : p)
                    if (!(std::abs(x) <= 1e24)) local.error("Transformed coordinates exceed the 3D coordinate range", "E_3D");
            }
        }

        Count count = vertices.size();
        for (auto f : faces) count += py::len(f.cast<py::tuple>()[0]);
        for (auto p : paths) count += py::len(p);
        local.charge(3 * count, 640 * count);
        item.painted = !faces.empty();
        item.self = item.painted && !paths.empty();
        const double w = paths.empty() ? 0.0 : width(shape);
        for (const auto &p : vertices) item.box.include(p);
        item.box.pad((0.5 + w * 0.5) * unit);
        const auto groups = shape.attr("scopes").cast<py::tuple>();
        if (!groups.empty())
            scopes[{motion, reinterpret_cast<std::uintptr_t>(groups[0].ptr())}].push_back(i);

        auto collect = [&](const Strip &strip, bool closed) {
            if (strip.empty()) throw py::value_error("empty assembly strip");
            for (size_t j = 1; j < strip.size(); ++j)
                support(lines, motion, i, vertex(vertices, strip[j-1]), vertex(vertices, strip[j]));
            if (closed)
                support(lines, motion, i, vertex(vertices, strip.back()), vertex(vertices, strip.front()));
        };
        for (auto face : faces) collect(face.cast<py::tuple>()[0].cast<Strip>(), true);
        for (auto path : paths) collect(path.cast<Strip>(), false);
        if (!item.painted && paths.size() == 1) {
            auto strip = paths[0].cast<Strip>();
            if (strip.empty()) throw py::value_error("empty assembly strip");
            if (vertex(vertices, strip.back()) < vertex(vertices, strip.front()))
                std::reverse(strip.begin(), strip.end());
            const auto &origin = vertex(vertices, strip.front());
            const double radius = w * unit * 0.5;
            item.ends = {{origin, radius, i}, {vertex(vertices, strip.back()), radius, i}};
            Polygon signature;
            signature.reserve(strip.size());
            for (auto j : strip) signature.push_back(rounded(sub(vertex(vertices, j), origin)));
            offsets[{motion, std::move(signature)}].push_back(item.ends.front());
        }
    }

    for (auto &spans : lines.groups) {
        if (spans.size() < 2) continue;
        sort_cost(ctx, spans.size());
        double end = -std::numeric_limits<double>::infinity();
        size_t owner = std::get<2>(spans.front());
        std::sort(spans.begin(), spans.end());
        for (const auto &[lo, hi, i] : spans) {
            if (lo < end - 1e-9) parts.link(i, owner);
            if (hi > end) {
                end = hi;
                owner = i;
            }
        }
    }
    for (auto &strokes : offsets.groups) nearby(ctx, parts, items, strokes);
    for (auto &ids : scopes.groups) attach(ctx, parts, items, ids);

    std::vector<Strip> groups(n);
    for (size_t i = 0; i < n; ++i)
        if (!pinned.contains(i)) groups[parts.find(i)].push_back(i);
    py::dict linked;
    for (size_t root = 0; root < n; ++root)
        for (auto i : groups[root])
            if (groups[root].size() > 1 || items[i].self) linked[py::int_(i)] = root;
    return linked;
}

}  // namespace

void bind_assemblies(py::module_ &m) {
    m.def("assembly_links", &assembly_links);
    m.def("face_islands", &face_islands);
}

}  // namespace vela3d::core
