#include "vela3d/core/paths.hpp"

#include "vela3d/core/budget.hpp"
#include "vela3d/core/geometry.hpp"
#include "vela3d/core/visibility.hpp"

#include <algorithm>
#include <charconv>
#include <cmath>
#include <limits>
#include <map>
#include <stdexcept>
#include <string_view>
#include <tuple>

namespace vela3d::core {
namespace {
constexpr double powers[] = {1., 10., 100., 1000., 10000., 100000., 1000000.,
                             10000000., 100000000., 1000000000., 10000000000.};

void validate(double value, int digits) {
    if (digits < 0 || digits > 10 || !std::isfinite(value)) {
        throw std::invalid_argument("invalid coordinate or decimal precision");
    }
}
} // namespace

double round_decimal(double value, int digits) {
    validate(value, digits);
    const double magnitude = std::abs(value);
    // Beyond 2^53 decimal units the nearest decimal converts back to value.
    if (magnitude >= 0x1p53) return value;
    const double scale = powers[digits];
    const double product = magnitude * scale;
    if (product > 0x1p53) return value;

    // An exact product may round *onto* a half integer (e.g. 2.675*100).
    // Only then can binary rounding affect which decimal to choose. Recover
    // the residual in one fused operation and break exact ties to even.
    // Both scale and the chosen numerator are exactly representable doubles.
    double integer = std::floor(product);
    const double fraction = product - integer;
    if (fraction == 0.5) {
        const double error = std::fma(magnitude, scale, -product);
        if (error > 0 || (error == 0 && (static_cast<std::uint64_t>(integer) & 1))) {
            ++integer;
        }
    } else if (fraction > 0.5) {
        ++integer;
    }
    return std::copysign(integer / scale, value);
}

std::string fmt(double value, int digits) {
    validate(value, digits);
    char buffer[std::numeric_limits<double>::max_exponent10 + 16];
    auto [end, error] = std::to_chars(buffer, buffer + sizeof(buffer), value,
                                     std::chars_format::fixed, digits);
    if (error != std::errc{}) throw std::runtime_error("cannot format projected coordinate");
    if (digits != 0) {
        while (end[-1] == '0') --end;
        if (end[-1] == '.') --end;
    }
    if (end == buffer + 2 && buffer[0] == '-' && buffer[1] == '0') return "0";
    return {buffer, end};
}

std::string xy(const Vec& point, int digits) {
    return fmt(point[0], digits) + " " + fmt(point[1], digits);
}

namespace {
using Index = std::size_t;
using Endpoint = std::optional<Index>;

bool between(const Vec& a, const Vec& b, const Vec& c) {
    const double x = b[0] - a[0], y = b[1] - a[1];
    const double u = c[0] - b[0], v = c[1] - b[1];
    return x * u + y * v >= 0 &&
           std::abs(x * v - y * u) <=
               1e-10 * std::max({std::abs(x), std::abs(y), std::abs(u), std::abs(v)});
}

// The z component is discarded only after clipping and visibility. All points
// entering this routine have z=0, so equality tests use only the projected pair.
void simplify(Polygon& points, bool closed, Budget& budget, SourceId at) {
    Index size = 0;
    for (const auto& p : points) {
        budget.poll(at);
        if (size && points[size - 1] == p) continue;
        while (size >= 2 && between(points[size - 2], points[size - 1], p)) {
            budget.poll(at);
            --size;
        }
        points[size++] = p;
    }
    Index first = 0;
    while (closed && size - first >= 3) {
        budget.poll(at);
        if (points[size - 1] == points[first] ||
            between(points[size - 2], points[size - 1], points[first])) {
            --size;
        } else if (between(points[size - 1], points[first], points[first + 1])) {
            ++first;
        } else {
            break;
        }
    }
    points.resize(size);
    if (first) points.erase(points.begin(), points.begin() + first);
}

Vec rounded(const Vec& v, int digits) {
    return {round_decimal(v[0], digits), round_decimal(v[1], digits), 0};
}

void compact(Polygon& points, bool closed, int digits, Budget& budget, SourceId at) {
    simplify(points, closed, budget, at);
    for (auto& point : points) {
        budget.poll(at);
        point = rounded(point, digits);
    }
    simplify(points, closed, budget, at);
}

void append(std::string& path, char command, std::string_view xy, Budget& budget, SourceId at) {
    if (xy.size() >= path.max_size() - path.size())
        throw Failure(ErrorCode::budget, at, "Generated string too long");
    budget.check_length(at, path.size() + 1 + xy.size());
    path.push_back(command);
    path.append(xy);
}

struct Run {
    Vec end;
    Count count;
};

struct Vertex {
    Vec position;
    std::vector<Run> outgoing;
};

struct Support {
    Index axis;
    // Keys are ordered along the dominant axis, with the second coordinate
    // breaking ties. Values count directed endpoints at each split location.
    std::map<std::pair<double, double>, std::int64_t> events;

    void add(const Vec& v, int delta) {
        events[{v[axis], v[1 - axis]}] += delta;
    }
    Vec point(const std::pair<double, double>& key) const {
        return axis == 0 ? Vec{key.first, key.second, 0} : Vec{key.second, key.first, 0};
    }
};

} // namespace

std::string boundary(std::span<const Polygon> pieces, int digits, Budget& budget, SourceId at) {
    // Maps provide lookup only. Supports and outgoing vertices are visited in
    // insertion order, and edges are consumed last-in-first-out as in Python.
    std::map<std::tuple<Index, double, double>, Index> lines;
    std::vector<Support> supports;
    for (const auto& piece : pieces) {
        if (piece.size() > std::numeric_limits<Count>::max() / 256)
            throw Failure(ErrorCode::budget, at, "3D operation counter overflow");
        budget.charge(at, piece.size(), piece.size() * 256);
        for (Index k = 0; k < piece.size(); ++k) {
            budget.poll(at);
            const auto& a = piece[k];
            const auto& b = piece[(k + 1) % piece.size()];
            const Vec p = rounded(a, 6), q = rounded(b, 6);
            if (p == q) continue;
            const Index i = std::abs(a[0] - b[0]) < std::abs(a[1] - b[1]), j = 1 - i;
            const double slope = (b[j] - a[j]) / (b[i] - a[i]);
            auto key = std::tuple{i, round_decimal(slope, 9), round_decimal(a[j] - slope * a[i], 7)};
            auto [it, inserted] = lines.try_emplace(key, supports.size());
            if (inserted) supports.push_back({i, {}});
            auto& support = supports[it->second];
            support.add(p, 1);
            support.add(q, -1);
        }
    }

    std::map<Vec, Index> lookup;
    std::vector<Vertex> vertices;
    for (const auto& support : supports) {
        std::int64_t winding = 0;
        Vec previous{};
        for (const auto& [key, delta] : support.events) {
            budget.poll(at);
            if (!delta) continue;
            const auto point = support.point(key);
            if (winding) {
                const Vec& from = winding > 0 ? previous : point;
                const Vec& to = winding > 0 ? point : previous;
                const Count count = static_cast<Count>(std::abs(winding));
                budget.charge(at, count);
                const auto [it, inserted] = lookup.try_emplace(from, vertices.size());
                if (inserted) vertices.push_back({from, {}});
                vertices[it->second].outgoing.push_back({to, count});
            }
            winding += delta;
            previous = point;
        }
    }

    std::string result;
    Polygon loop;
    for (auto& start : vertices) {
        budget.poll(at);
        if (start.outgoing.empty()) continue;
        loop.clear();
        auto* v = &start;
        do {
            budget.poll(at);
            if (v->outgoing.empty()) throw Failure(ErrorCode::geometry, at, "Face boundary is not closed");
            loop.push_back(v->position);
            auto& edge = v->outgoing.back();
            const auto next = lookup.find(edge.end);
            if (next == lookup.end()) throw Failure(ErrorCode::geometry, at, "Face boundary is not closed");
            if (!--edge.count) v->outgoing.pop_back();
            v = &vertices[next->second];
        } while (v != &start || !start.outgoing.empty());

        compact(loop, true, digits, budget, at);
        if (loop.size() < 3) continue;
        const auto begin = result.size();
        for (const auto& point : loop) {
            budget.poll(at);
            append(result, result.size() == begin ? 'M' : 'L', xy(point, digits), budget, at);
        }
        append(result, 'Z', {}, budget, at);
        budget.string(at, result.size() - begin);
    }
    budget.string(at, result.size());
    return result;
}

namespace {
// Count but stop storing an oversized outline. The reference charges a single
// string only after all edge tests, except for a static two-point line.
struct StrokeWriter {
    const Shape& shape;
    int digits;
    bool interpolate;
    Budget& budget;
    std::string path;
    std::optional<Line> line;
    Count length = 0;

    void coordinate(char command, const std::string& text) {
        if (text.size() >= std::numeric_limits<Count>::max() - length)
            throw Failure(ErrorCode::budget, shape.at, "String too long");
        length += text.size() + 1;
        if (length <= budget.limits.string) append(path, command, text, budget, shape.at);
    }

    void emit(Polygon& points) {
        if (!interpolate) compact(points, false, digits, budget, shape.at);
        if (points.size() < 2) return;
        std::string last = xy(points.front(), digits);
        bool started = false;
        for (Index i = 1; i < points.size(); ++i) {
            budget.poll(shape.at);
            auto text = xy(points[i], digits);
            if (interpolate && text == last) continue;
            if (!started) {
                if (length == 0 && shape.kind == Kind::line && points.size() == 2) {
                    line = Line{last, text};
                } else {
                    line.reset();
                }
                coordinate('M', last);
                started = true;
            }
            coordinate('L', text);
            last = std::move(text);
        }
    }

    Payload finish() {
        if (line) return std::move(*line);
        if (length > budget.limits.string) budget.string(shape.at, length);
        return std::move(path);
    }
};

struct Node {
    Vec position;
    std::vector<std::pair<Index, Index>> neighbors;
};

// A clip or occlusion cut is always a new terminal; only the same original
// vertex index can join two visible edges. Non-round caps additionally need
// a matching direction and a forward collinearity check during traversal.
struct MeshGraph {
    std::map<std::tuple<Index, bool, double>, Index> indices;
    std::vector<Node> nodes;
    std::vector<unsigned char> used;
    bool bends;

    Index node(Endpoint id, const Vec& p, bool axis, double slope) {
        if (id) {
            auto [it, fresh] = indices.try_emplace(std::tuple{*id, axis, slope}, nodes.size());
            if (!fresh) {
                nodes[it->second].position = p;
                return it->second;
            }
        }
        nodes.push_back({p, {}});
        return nodes.size() - 1;
    }

    void add(Endpoint start, const Vec& a, Endpoint end, const Vec& b) {
        bool axis = false;
        double slope = 0;
        if (!bends) {
            const double x = b[0] - a[0], y = b[1] - a[1];
            axis = std::abs(x) < std::abs(y);
            slope = round_decimal(axis ? x / y : y / x, 10);
        }
        const Index i = node(start, a, axis, slope);
        const Index j = node(end, b, axis, slope);
        nodes[i].neighbors.emplace_back(used.size(), j);
        nodes[j].neighbors.emplace_back(used.size(), i);
        used.push_back(0);
    }

    void walk(StrokeWriter& writer) {
        Polygon path;
        const auto at = writer.shape.at;
        // Record odd degrees before consuming any neighbors.
        std::vector<Index> odd;
        for (Index i = 0; i < nodes.size(); ++i) {
            writer.budget.poll(at);
            if (nodes[i].neighbors.size() % 2) odd.push_back(i);
        }
        auto visit = [&](Index start) {
            writer.budget.poll(at);
            while (!nodes[start].neighbors.empty()) {
                Index p = start;
                path.clear();
                path.push_back(nodes[p].position);
                while (!nodes[p].neighbors.empty()) {
                    writer.budget.poll(at);
                    auto& neighbors = nodes[p].neighbors;
                    const auto [edge, q] = neighbors.back();
                    if (used[edge]) {
                        neighbors.pop_back();
                        continue;
                    }
                    if (!bends && path.size() > 1 &&
                        !between(path[path.size() - 2], path.back(), nodes[q].position)) {
                        break;
                    }
                    neighbors.pop_back();
                    used[edge] = 1;
                    path.push_back(nodes[q].position);
                    p = q;
                }
                if (path.size() > 1) writer.emit(path);
            }
        };
        for (auto index : odd) visit(index);
        for (Index i = 0; i < nodes.size(); ++i) visit(i);
    }
};

bool coincident(const Vec& a, const Vec& b) {
    return std::abs(a[0] - b[0]) <= 1e-10 && std::abs(a[1] - b[1]) <= 1e-10;
}

} // namespace

Payload outlines(const Shape& shape, std::span<const Vec> vertices, const View& view,
                 const Visibility& vis, int digits, bool interpolate, Budget& budget, Trace* trace,
                 std::span<const unsigned char> selected, std::string& hidden, Trace* hidden_trace) {
    const bool join = shape.kind == Kind::mesh && shape.simple_stroke && !interpolate;
    StrokeWriter writer{shape, digits, interpolate, budget, {}, {}};
    StrokeWriter concealed{shape, digits, false, budget, {}, {}};
    MeshGraph graph{{}, {}, {}, shape.round_cap};
    Polygon path, fragment;
    for (size_t k = 0; k < shape.paths.size(); ++k) {
        if (!selected.empty() && !selected[k]) continue;
        const auto& strip = shape.paths[k];
        path.clear();
        Endpoint last;
        for (Index n = 1; n < strip.size(); ++n) {
            budget.charge(shape.at, 1, 96);
            const auto i = strip[n - 1], j = strip[n];
            const auto edge = view.segment(vertices[i], vertices[j]);
            if (!edge) continue;
            const auto& [first, second] = *edge;
            for (auto [a, b, left, right, covered] :
                 vis.edge(first, second, shape.at, trace != nullptr, shape.contours.hidden)) {
                budget.poll(shape.at);
                Endpoint start, end;
                if (coincident(a, first) && view.contains(vertices[i])) {
                    start = i;
                    a = first;
                }
                if (coincident(b, second) && view.contains(vertices[j])) {
                    end = j;
                    b = second;
                }
                auto* provenance = covered ? hidden_trace : trace;
                if (provenance && std::max(std::abs(a[0] - b[0]), std::abs(a[1] - b[1])) > 1e-7) {
                    budget.charge(shape.at, 1, 128);
                    provenance->push_back({static_cast<std::int64_t>(i), static_cast<std::int64_t>(j),
                                      start ? -1 : left, end ? -1 : right});
                }
                a[2] = b[2] = 0;
                if (covered) {
                    // Hidden strokes keep independent subpaths for dash phases.
                    fragment = {a, b};
                    concealed.emit(fragment);
                } else if (join) {
                    if (coincident(a, b)) continue;
                    budget.charge(shape.at, 2, 640);
                    graph.add(start, a, end, b);
                } else {
                    if (path.empty() || !start || start != last) {
                        if (!path.empty()) writer.emit(path);
                        path.clear();
                        path.push_back(a);
                    }
                    path.push_back(b);
                    last = end;
                }
            }
        }
        if (!path.empty()) writer.emit(path);
    }
    if (join) graph.walk(writer);
    if (shape.contours.hidden) hidden = std::get<std::string>(concealed.finish());
    return writer.finish();
}

} // namespace vela3d::core
