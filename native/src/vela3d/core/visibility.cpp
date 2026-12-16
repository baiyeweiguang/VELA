#include "vela3d/core/visibility.hpp"
#include "vela3d/core/geometry.hpp"

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <limits>
#include <stdexcept>
#include <unordered_map>

namespace vela3d::core {
namespace {

constexpr double area_floor = 1e-12;
constexpr double depth_epsilon = 1e-10;
// Suppress numerical slivers in provenance only, never in clipping itself.
constexpr double trace_area = 1e-7;

bool overlaps(const Bounds& a, const Bounds& b) {
    return a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3];
}

// Twice the signed area, using the same triangle order and summation as
// Python's sum(float). This matters when a sliver is near area_floor.
double area(std::span<const Vec> points, Budget& budget, SourceId at) {
    if (points.size() < 3) return 0.0;
    const auto& p = points.front();
    double total = 0.0;
#ifndef VELA_PY_LEGACY_SUM
    double error = 0.0;
#endif
    for (std::size_t i = 1; i < points.size(); ++i) {
        budget.poll(at);
        const double x = cross(sub(points[i - 1], p), sub(points[i], p))[2];
        const double next = total + x;
#ifndef VELA_PY_LEGACY_SUM
        error += std::abs(total) >= std::abs(x) ? (total - next) + x : (x - next) + total;
#endif
        total = next;
    }
#ifndef VELA_PY_LEGACY_SUM
    if (error != 0.0 && std::isfinite(error)) return total + error;
#endif
    return total;
}

double plane_value(const Plane& plane, const Vec& p) {
    return dot(plane.first, p) + plane.second;
}

double distance(const Face& face, const Vec& p, double tolerance) {
    const double value = plane_value(face.depth, p);
    return std::abs(value) <= tolerance ? 0.0 : value;
}

std::optional<Interval> covered(const Face& face, const Vec& a, const Vec& b,
                                Budget& budget, SourceId at) {
    const double tolerance = depth_epsilon *
        std::max({face.max_depth, std::abs(a[2]), std::abs(b[2])});
    const double u = distance(face, a, tolerance);
    const double v = distance(face, b, tolerance);
    if (std::max(u, v) <= 0) return std::nullopt;
    auto span = interval(a, b, face.edges, &budget, at);
    if (span) {
        auto& [lo, hi] = *span;
        if (u < 0) lo = std::max(lo, u / (u - v));
        if (v < 0) hi = std::min(hi, u / (u - v));
        if (hi > lo) return span;
    }
    return std::nullopt;
}

struct Signs {
    bool negative = false, positive = false;
    void add(double value) {
        negative |= value < 0;
        positive |= value > 0;
    }
};

Signs depth_test(const Face& face, std::span<const Vec> points, std::vector<double>& ds,
                 Budget& budget, SourceId at) {
    double z = face.max_depth;
    for (const Vec& p : points) {
        budget.poll(at);
        z = std::max(z, std::abs(p[2]));
    }
    Signs signs;
    ds.clear();
    for (const Vec& p : points) {
        budget.poll(at);
        ds.push_back(distance(face, p, depth_epsilon * z));
        signs.add(ds.back());
    }
    return signs;
}

// Subtract the mask's footprint intersected with the half-space behind its
// depth plane. Defer committing cuts until the overlap has positive area.
// The original polygon is moved intact on rejection, preserving vertex order.
bool subtract(const Face& mask, Polygon&& subject, std::size_t index,
              std::vector<Polygon>& output, std::vector<double>& ds,
              Budget& budget, SourceId at) {
    budget.charge(at, subject.size() + mask.edges.size());
    const auto first = output.size();
    const auto keep = [&] {
        output.resize(first);
        output.push_back(std::move(subject));
        return false;
    };
    const auto in_front = [&](Signs signs) {
        // In a coplanar tie the later face wins.
        return !signs.positive && (signs.negative || mask.index < index);
    };
    if (in_front(depth_test(mask, subject, ds, budget, at))) return keep();

    std::span<const Vec> inside = subject;
    Polygon clipped;
    const auto cut = [&] {
        auto [inner, outer] = split(inside, ds, &budget, at);
        clipped = std::move(inner);
        inside = clipped;
        output.push_back(std::move(outer));
    };
    for (const auto& plane : mask.edges) {
        budget.charge(at, inside.size());
        ds.clear();
        Signs signs;
        for (const auto& p : inside) {
            budget.poll(at);
            ds.push_back(plane_value(plane, p));
            signs.add(ds.back());
        }
        if (!signs.positive) return keep();
        if (signs.negative) cut();
    }
    const Signs signs = depth_test(mask, inside, ds, budget, at);
    if (in_front(signs)) return keep();
    if (signs.negative) cut();
    const auto removed = area(inside, budget, at);
    if (removed <= area_floor) return keep();

    // Charge even the tiny fragments that the reference discards.
    Count allocated = 0;
    for (auto i = first; i < output.size(); ++i) {
        budget.poll(at);
        const Count units = 1 + output[i].size();
        if (units > (std::numeric_limits<Count>::max() - allocated) / 96)
            throw Failure(ErrorCode::budget, at, "3D operation counter overflow");
        allocated += 96 * units;
    }
    budget.charge(at, output.size() - first, allocated);
    auto dest = output.begin() + first;
    for (auto it = dest; it != output.end(); ++it) {
        if (area(*it, budget, at) > area_floor) {
            if (dest != it) *dest = std::move(*it);
            ++dest;
        }
    }
    output.erase(dest, output.end());
    return removed > trace_area;
}

}  // namespace

Bounds bounds(std::span<const Vec> points, Budget* budget, SourceId at) {
    if (points.empty()) throw std::invalid_argument("bounds of an empty polygon");
    const auto& p = points.front();
    Bounds result{p[0], p[1], p[0], p[1]};
    for (const auto& q : points.subspan(1)) {
        if (budget) budget->poll(at);
        result[0] = std::min(result[0], q[0]);
        result[1] = std::min(result[1], q[1]);
        result[2] = std::max(result[2], q[0]);
        result[3] = std::max(result[3], q[1]);
    }
    return result;
}

std::vector<Interval> uncovered(std::vector<Interval> spans, double end,
                                Budget* budget, SourceId at) {
    std::sort(spans.begin(), spans.end(), [&](const Interval& a, const Interval& b) {
        if (budget) budget->poll(at);
        return a < b;
    });
    // Each hidden interval contributes at most one gap before it.
    double start = 0;
    std::size_t count = 0;
    for (auto [lo, hi] : spans) {
        if (budget) budget->poll(at);
        if (lo > start) spans[count++] = {start, lo};
        start = std::max(hi, start);
    }
    spans.resize(count);
    if (start < end) spans.emplace_back(start, end);
    return spans;
}

std::optional<Face> Face::create(Polygon points, std::size_t index, Paint color,
                                 Budget& budget, SourceId at) {
    const double size = area(points, budget, at);
    if (std::abs(size) < area_floor) return std::nullopt;
    if (size < 0) std::reverse(points.begin(), points.end());
    const Vec& origin = points.front();
    Vec best{};
    std::vector<Plane> edges;
    edges.reserve(points.size());
    double max_depth = 0;
    for (std::size_t i = 0; i < points.size(); ++i) {
        budget.poll(at);
        const auto& a = points[i];
        const auto& b = i + 1 == points.size() ? origin : points[i + 1];
        max_depth = std::max(max_depth, std::abs(a[2]));
        const auto d = sub(b, a);
        if (d[0] != 0 || d[1] != 0) {
            const Vec normal{-d[1], d[0], 0};
            edges.emplace_back(normal, -dot(normal, a));
        }
        const auto v = cross(sub(a, origin), sub(b, origin));
        if (std::abs(v[2]) > std::abs(best[2])) best = v;
    }
    const auto normal = mul(best, -1.0 / best[2]);
    const Plane depth{normal, -dot(normal, origin)};
    const auto box = bounds(points, &budget, at);
    return Face{std::move(points), box, std::move(edges), depth, index, color, max_depth};
}

Tree::Tree(std::span<const Bounds> boxes, Budget& budget, SourceId at)
    : budget_(budget), at_(at) {
    // The scene has already charged the item tree before computing boxes.
    items_.reserve(boxes.size());
    for (std::size_t i = 0; i < boxes.size(); ++i) {
        budget.poll(at);
        items_.push_back({boxes[i], i});
    }
    build(items_, 0);
}

Tree::Tree(std::span<const Face> faces, Budget& budget, SourceId at)
    : budget_(budget), at_(at) {
    const Count n = faces.size();
    if (n > std::numeric_limits<Count>::max() / 192)
        throw Failure(ErrorCode::budget, at, "3D operation counter overflow");
    budget.charge(at, n * std::bit_width(n), n * 192);
    items_.reserve(faces.size());
    for (std::size_t i = 0; i < faces.size(); ++i) {
        budget.poll(at);
        items_.push_back({faces[i].box, i});
    }
    build(items_, 0);
}

void Tree::build(std::span<Item> items, std::size_t begin) {
    if (items.empty()) return;
    auto box = items.front().box;
    for (const auto& item : items.subspan(1)) {
        budget_.poll(at_);
        box[0] = std::min(box[0], item.box[0]);
        box[1] = std::min(box[1], item.box[1]);
        box[2] = std::max(box[2], item.box[2]);
        box[3] = std::max(box[3], item.box[3]);
    }
    const auto node = nodes_.size();
    if (items.size() <= 8) {
        nodes_.push_back({box, begin, items.size(), node + 1});
        return;
    }
    nodes_.push_back({box, begin, 0, 0});
    const int axis = box[3] - box[1] > box[2] - box[0] ? 1 : 0;
    const auto key = [axis](const Item& entry) {
        const auto& b = entry.box;
        // An item crossing the near plane has an unbounded box. Avoid
        // (-inf + inf) in the sort key; its broad-phase query is existential.
        return std::isinf(b[axis]) ? 0.0 : b[axis] + b[axis + 2];
    };
    std::stable_sort(items.begin(), items.end(), [&](const Item& a, const Item& b) {
        budget_.poll(at_);
        return key(a) < key(b);
    });
    const auto mid = items.size() / 2;
    build(items.first(mid), begin);
    build(items.subspan(mid), begin + mid);
    nodes_[node].skip = nodes_.size();
}

template <typename Visitor>
bool Tree::visit(const Bounds& box, SourceId at, Visitor&& visitor) const {
    std::size_t cursor = 0;
    while (cursor < nodes_.size()) {
        budget_.poll(at);
        const auto& node = nodes_[cursor++];
        if (!overlaps(box, node.box)) {
            cursor = node.skip;
            continue;
        }
        for (auto i = node.begin; i < node.begin + node.count; ++i) {
            const auto& item = items_[i];
            if (overlaps(box, item.box) && !visitor(item.index)) return false;
        }
    }
    return true;
}

bool Tree::overlaps_other(const Bounds& box, std::size_t self) const {
    return !visit(box, at_, [self](auto i) { return i == self; });
}

Visibility::Visibility(std::span<const Face> faces, Budget& b, SourceId at)
    : budget(b), faces_(faces), tree_(faces, b, at) {}

std::vector<const Face*> Visibility::candidates(const Bounds& box) const {
    std::vector<const Face*> result;
    tree_.visit(box, tree_.at_, [&](auto i) {
        result.push_back(&faces_[i]);
        return true;
    });
    return result;
}

std::vector<Polygon> Visibility::surface(const Face& face, SourceId at, Trace* trace) const {
    const auto first = trace ? trace->size() : 0;
    std::vector<Polygon> pieces, next;
    std::vector<double> distances;
    pieces.push_back(face.points);
    tree_.visit(face.box, at, [&](std::size_t i) {
        const auto& other = faces_[i];
        if (face.index == other.index) return true;
        next.clear();
        bool cut = false;
        for (auto& p : pieces)
            cut |= subtract(other, std::move(p), face.index, next, distances, budget, at);
        if (trace && cut) {
            budget.charge(at, 1, 128);
            trace->push_back({face.source, -2, other.source, static_cast<std::int64_t>(next.size())});
        }
        pieces.swap(next);
        return !pieces.empty();
    });
    if (trace) {
        const auto visible = std::count_if(pieces.begin(), pieces.end(), [&](const auto& p) {
            return area(p, budget, at) > trace_area;
        });
        if (!visible) trace->resize(first);
        else {
            budget.charge(at, 1, 128);
            trace->push_back({face.source, -1, static_cast<std::int64_t>(face.points.size()),
                              trace->size() == first ? 1 : static_cast<std::int64_t>(visible)});
        }
    }
    return pieces;
}

std::vector<Visibility::Segment> Visibility::edge(const Vec& a, const Vec& b, SourceId at,
                                                   bool trace, bool include_hidden) const {
    std::unordered_map<double, std::int64_t> owners;
    std::vector<Interval> hidden;
    const bool complete = tree_.visit(bounds(std::array{a, b}), at, [&](std::size_t i) {
        const auto& face = faces_[i];
        budget.charge(at, face.edges.size() + 1, 64);
        if (auto span = covered(face, a, b, budget, at)) {
            if (*span == Interval{0, 1}) return false;
            if (trace) {
                budget.charge(at, 1, 128);
                owners[span->first] = owners[span->second] = face.source;
            }
            hidden.push_back(*span);
        }
        return true;
    });
    // Compute both channels from one union. Only occluders inside the view
    // count as hidden; clipping at the frustum never creates a dashed edge.
    std::vector<Segment> result;
    auto emit = [&](double lo, double hi, bool concealed) {
        if (concealed) budget.charge(at, 1, 96);
        result.push_back({lerp(a, b, lo), lerp(a, b, hi),
                          trace && lo != 0 ? owners.at(lo) : -2,
                          trace && hi != 1 ? owners.at(hi) : -2, concealed});
    };
    double cursor = 0;
    if (complete) {
        for (auto [lo, hi] : uncovered(std::move(hidden), 1, &budget, at)) {
            budget.poll(at);
            // Adjacent faces can disagree on a shared intersection by a
            // few ulps. A zero-length visible gap must not restart a dash
            // pattern or change the number of hidden subpaths every frame.
            if (include_hidden && lo > 0 && hi < 1 &&
                (hi - lo) * std::max(std::abs(a[0] - b[0]), std::abs(a[1] - b[1])) <= 1e-10)
                continue;
            if (include_hidden && cursor < lo) emit(cursor, lo, true);
            emit(lo, hi, false);
            cursor = hi;
        }
    }
    if (include_hidden && cursor < 1) emit(cursor, 1, true);
    return result;
}

bool Visibility::visible(const Vec& p, SourceId at) const {
    return tree_.visit({p[0], p[1], p[0], p[1]}, at, [&](std::size_t i) {
        const auto& face = faces_[i];
        budget.charge(at, face.edges.size() + 1);
        const double tol = depth_epsilon * std::max(face.max_depth, std::abs(p[2]));
        if (distance(face, p, tol) <= 0) return true;
        for (const auto& plane : face.edges) {
            budget.poll(at);
            if (plane_value(plane, p) < 0) return true;
        }
        return false;
    });
}

}  // namespace vela3d::core
