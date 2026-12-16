#include "vela3d/extend/model.hpp"
#include "vela3d/core/exact.hpp"

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <limits>
#include <set>
#include <utility>
#include <vector>

namespace vela3d::extend {
using core::Count;
using core::ExactSum;
using core::xyz;

namespace {

using Point = std::array<double, 2>;
using Ring = std::vector<size_t>;

// Each fast path uses at most five rounded operations along a term.
// The absolute floor also rejects differences affected by underflow.
bool separated(double a, double b) {
    using F = std::numeric_limits<double>;
    return std::abs(a - b) > std::max(F::min(), 8 * F::epsilon() * (std::abs(a) + std::abs(b)));
}

int turn(const Point& a, const Point& b, const Point& c) {
    const double l = (b[0] - a[0]) * (c[1] - a[1]);
    const double r = (b[1] - a[1]) * (c[0] - a[0]);
    if (separated(l, r)) return l > r ? 1 : -1;
    if ((a[0] == b[0] && a[0] == c[0]) || (a[1] == b[1] && a[1] == c[1])) return 0;
    ExactSum<2> det;
    for (int i = 0; i < 2; ++i) {
        det.add_product(a[i], b[1 - i], 1 - 2 * i);
        det.add_product(b[i], c[1 - i], 1 - 2 * i);
        det.add_product(c[i], a[1 - i], 1 - 2 * i);
    }
    return det.sign();
}

bool nearer(const Point& a, const Point& b, const Point& h) {
    auto squared = [&](const Point& p) {
        const double x = p[0] - h[0], y = p[1] - h[1];
        return x * x + y * y;
    };
    const double da = squared(a), db = squared(b);
    if (separated(da, db)) return da < db;
    ExactSum<2> delta;
    for (int i = 0; i < 2; ++i) {
        delta.add_product(a[i], a[i], 1);
        delta.add_product(b[i], b[i], -1);
        delta.add_product(a[i], h[i], -2);
        delta.add_product(b[i], h[i], 2);
    }
    return delta.sign() < 0;
}

bool intersect(const Point& a, const Point& b, const Point& c, const Point& d) {
    for (int i = 0; i < 2; ++i)
        if (std::max(a[i], b[i]) < std::min(c[i], d[i]) ||
            std::max(c[i], d[i]) < std::min(a[i], b[i])) return false;
    return turn(a, b, c) * turn(a, b, d) <= 0 && turn(c, d, a) * turn(c, d, b) <= 0;
}

size_t prev(const Ring& ring, size_t i) {
    return ring[i ? i - 1 : ring.size() - 1];
}

size_t next(const Ring& ring, size_t i) {
    return ring[(i + 1) % ring.size()];
}

// Rings store indices into the original point order. Winding corrections
// and the duplicate ends of a bridge never change the output vertex IDs.
struct Contours {
    const Context& ctx;
    std::vector<Point> xy;
    std::vector<Ring> rings;
    std::vector<size_t> levels;
    std::vector<Ring> caps;

    explicit Contours(const Context& ctx) : ctx(ctx) {}

    void add_ring(py::handle raw) {
        if (!py::isinstance<py::list>(raw) || py::len(raw) < 3)
            ctx.error("Each extrude contour needs at least three points");
        const Count count = py::len(raw);
        ctx.capacity(3 * (xy.size() + count - 1));
        ctx.charge(count, 160 * count);
        const size_t start = xy.size();
        for (py::handle p : raw) xy.push_back(ctx.point2(p));
        if (xy.back() == xy[start]) xy.pop_back();
        const Count n = xy.size() - start;
        if (n < 3) ctx.error("Each extrude contour needs at least three distinct points");
        ctx.charge(4 * n * (2 * start + n), 1024 * n);
        auto& ring = rings.emplace_back();
        ring.reserve(n);
        for (size_t i = start; i < xy.size(); ++i) ring.push_back(i);
    }

    void read(py::handle profile) {
        if (py::isinstance<py::list>(profile) && py::len(profile)) {
            py::handle first = PyList_GET_ITEM(profile.ptr(), 0);
            if (PyList_Check(first.ptr()) && PyList_GET_SIZE(first.ptr()) &&
                PyList_Check(PyList_GET_ITEM(first.ptr(), 0))) {
                for (py::handle ring : profile) add_ring(ring);
            } else {
                add_ring(profile);
            }
        } else if (py::isinstance<py::str>(profile) ||
                   py::isinstance(profile, py::module_::import("vela.path_metrics").attr("Path2D"))) {
            // Keep SVG parsing and curve sampling shared with the 2D path API.
            auto sample = py::module_::import("vela.std3d_extrude").attr("_svg_rings");
            for (py::handle ring : sample(ctx.vm, profile, ctx.at)) add_ring(ring);
        } else {
            ctx.error("extrude expects a nonempty point sequence, an array of contours or a closed SVG path");
        }
    }

    int orient(size_t a, size_t b, size_t c) const {
        return turn(xy[a], xy[b], xy[c]);
    }

    bool inside(size_t p, const Ring& ring) const {
        bool odd = false;
        size_t a = ring.back();
        for (auto b : ring) {
            if ((xy[a][1] > xy[p][1]) != (xy[b][1] > xy[p][1]))
                odd ^= (orient(a, b, p) > 0) == (xy[b][1] > xy[a][1]);
            a = b;
        }
        return odd;
    }

    void validate() const {
        if (std::set<Point>(xy.begin(), xy.end()).size() != xy.size())
            ctx.error("extrude contour vertices repeat or touch");
        std::vector<std::pair<size_t, size_t>> edges;
        edges.reserve(xy.size());
        for (const auto& ring : rings) {
            for (size_t i = 0; i < ring.size(); ++i) {
                const auto a = prev(ring, i), b = ring[i], c = next(ring, i);
                if (!orient(a, b, c) &&
                    !(std::min(xy[a], xy[c]) < xy[b] && xy[b] < std::max(xy[a], xy[c])))
                    ctx.error("extrude contour contains backtracking or overlapping edges");
                edges.emplace_back(a, b);
            }
        }
        for (size_t i = 0; i < edges.size(); ++i) {
            ctx.charge();
            const auto [a, b] = edges[i];
            for (size_t j = 0; j < i; ++j) {
                const auto [c, d] = edges[j];
                if (a != c && a != d && b != c && b != d &&
                    intersect(xy[a], xy[b], xy[c], xy[d]))
                    ctx.error("extrude does not support self-intersecting, crossing or touching contours");
            }
        }
    }

    size_t rightmost(const Ring& ring) const {
        return std::max_element(ring.begin(), ring.end(), [&](auto i, auto j) {
            return xy[i] < xy[j];
        }) - ring.begin();
    }

    void normalize() {
        for (const auto& ring : rings) {
            size_t level = 0;
            for (const auto& other : rings)
                if (&ring != &other && inside(ring.front(), other)) ++level;
            levels.push_back(level);
        }
        for (size_t i = 0; i < rings.size(); ++i) {
            auto& ring = rings[i];
            // A simple ring's lexicographic maximum is a strict convex
            // corner after rejecting backtracking. Its turn gives winding.
            auto k = rightmost(ring);
            bool ccw = orient(prev(ring, k), ring[k], next(ring, k)) > 0;
            if (ccw != (levels[i] % 2 == 0)) std::reverse(ring.begin(), ring.end());
        }
    }

    void bridge(Ring& shell, const Ring& hole, size_t j) const {
        const auto h = hole[j];
        ctx.charge(shell.size() * std::bit_width(shell.size()), 256 * shell.size());
        std::vector<size_t> candidates;
        for (size_t i = 0; i < shell.size(); ++i)
            if (xy[shell[i]][0] > xy[h][0]) candidates.push_back(i);
        std::stable_sort(candidates.begin(), candidates.end(), [&](auto i, auto k) {
            return nearer(xy[shell[i]], xy[shell[k]], xy[h]);
        });
        for (auto i : candidates) {
            const auto a = prev(shell, i), b = shell[i], c = next(shell, i);
            const bool left = orient(a, b, h) > 0, right = orient(b, c, h) > 0;
            if (!(orient(a, b, c) > 0 ? left && right : left || right)) continue;
            ctx.charge(4 * shell.size());
            size_t u = shell.back();
            bool blocked = false;
            for (auto v : shell) {
                if (b != u && b != v && intersect(xy[h], xy[b], xy[u], xy[v])) {
                    blocked = true;
                    break;
                }
                u = v;
            }
            if (blocked) continue;
            Ring chord;
            chord.reserve(hole.size() + 2);
            chord.insert(chord.end(), hole.begin() + j, hole.end());
            chord.insert(chord.end(), hole.begin(), hole.begin() + j + 1);
            chord.push_back(b);
            shell.insert(shell.begin() + i + 1, chord.begin(), chord.end());
            return;
        }
        ctx.error("extrude could not connect a hole to the boundary");
    }

    void triangulate(Ring work) {
        bool convex = true;
        for (size_t i = 0; i < work.size(); ++i)
            if (orient(prev(work, i), work[i], next(work, i)) < 0) {
                convex = false;
                break;
            }
        if (convex) {
            caps.push_back(std::move(work));
            return;
        }
        while (work.size() >= 3) {
            bool clipped = false;
            for (size_t i = 0; i < work.size(); ++i) {
                auto a = prev(work, i), b = work[i], c = next(work, i);
                if (orient(a, b, c) <= 0) continue;
                ctx.charge(4 * work.size());
                if (std::any_of(work.begin(), work.end(), [&](size_t p) {
                    return p != a && p != b && p != c && orient(a, b, p) >= 0 &&
                           orient(b, c, p) >= 0 && orient(c, a, p) >= 0;
                })) continue;
                caps.push_back({a, b, c});
                work.erase(work.begin() + i);
                clipped = true;
                break;
            }
            if (!clipped) ctx.error("extrude could not triangulate the contour");
        }
    }

    void make_caps() {
        ctx.capacity(3 * xy.size(), 3 * xy.size());
        ctx.charge(3 * xy.size(), 384 * xy.size());
        for (size_t i = 0; i < rings.size(); ++i) {
            if (levels[i] % 2) continue;
            Ring shell = rings[i];
            // Bridge holes from right to left so an unprocessed hole cannot
            // intersect the segment to a shell vertex strictly to its right.
            std::vector<std::pair<size_t, size_t>> holes;
            for (size_t j = 0; j < rings.size(); ++j)
                if (levels[j] == levels[i] + 1 && inside(rings[j].front(), shell))
                    holes.emplace_back(j, rightmost(rings[j]));
            auto right = [&](auto hole) { return xy[rings[hole.first][hole.second]]; };
            std::sort(holes.begin(), holes.end(), [&](auto a, auto b) { return right(a) > right(b); });
            for (auto [j, k] : holes) bridge(shell, rings[j], k);
            triangulate(std::move(shell));
        }
    }

    py::dict mesh(double depth) const {
        const size_t n = xy.size();
        ctx.reserve(2 * n, n + 2 * caps.size());
        py::list vertices, faces, edges;
        for (double z : {0.0, depth})
            for (auto [x, y] : xy) vertices.append(xyz({x, y, z}));
        for (const auto& cap : caps) {
            py::list bottom, top;
            for (size_t i = 0; i < cap.size(); ++i) {
                bottom.append(static_cast<double>(cap[cap.size() - 1 - i]));
                top.append(static_cast<double>(cap[i] + n));
            }
            faces.append(bottom);
            faces.append(top);
        }
        for (const auto& ring : rings) {
            double i = static_cast<double>(ring.back());
            for (auto b : ring) {
                const double j = static_cast<double>(b);
                faces.append(py::list(py::make_tuple(i, j, j + n, i + n)));
                edges.append(py::list(py::make_tuple(i, j)));
                edges.append(py::list(py::make_tuple(i + n, j + n)));
                edges.append(py::list(py::make_tuple(i, i + n)));
                i = j;
            }
        }
        py::dict result;
        result["vertices"] = vertices;
        result["faces"] = faces;
        result["edges"] = edges;
        return result;
    }
};

}  // namespace

py::object extrude(Context& ctx, py::list args) {
    ctx.arity(args, "extrude", 2);
    const double depth = ctx.positive(args[1]);
    Contours contours(ctx);
    contours.read(args[0]);
    contours.validate();
    contours.normalize();
    contours.make_caps();
    return contours.mesh(depth);
}

}  // namespace vela3d::extend
