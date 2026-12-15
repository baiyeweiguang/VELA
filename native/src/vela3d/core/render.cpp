#include "vela3d/core/render.hpp"
#include "vela3d/core/conics.hpp"
#include "vela3d/core/paths.hpp"
#include "vela3d/core/visibility.hpp"

#include <algorithm>
#include <bit>
#include <cmath>
#include <iterator>
#include <limits>
#include <map>
#include <unordered_map>

namespace vela3d::core {
namespace {
struct Item {
    Polygon vertices;
    std::optional<Ellipse> oval;
    std::vector<Interval> clipped;
    std::size_t first = 0, end = 0;
};

Polygon local_vertices(Shape& shape, const View& view, Budget& budget) {
    const auto& vertices = samples(shape, budget);
    budget.charge(shape.at, vertices.size(), vertices.size() * 120);
    Polygon result;
    result.reserve(vertices.size());
    for (const auto& p : vertices) {
        budget.poll(shape.at);
        result.push_back(view.local(p));
    }
    return result;
}

std::vector<Item> project_items(Scene& scene, const View& view, Budget& budget) {
    std::vector<Item> items;
    items.reserve(scene.shapes.size());
    std::vector<std::size_t> disks;
    for (auto& shape : scene.shapes) {
        budget.charge(shape.at, 1, 256);
        auto& item = items.emplace_back();
        if (shape.oval && shape.simple_stroke)
            item.oval = project(view, *shape.oval, scene.digits);
        if (item.oval) {
            item.clipped = item.oval->clipped(view);
            if (!shape.faces.empty()) {
                if (!item.clipped.empty()) item.oval.reset();
                else disks.push_back(items.size() - 1);
            }
        }
        if (!item.oval) item.vertices = local_vertices(shape, view, budget);
    }

    // Only isolated disks may use an analytic fill. If a disk can occlude
    // anything, its drawn and occluding outlines must be the same polygon.
    const auto n = items.size();
    if (disks.empty() || n < 2) return items;
    budget.charge(scene.at, n * std::bit_width(n), n * 192);
    std::vector<Bounds> boxes;
    boxes.reserve(n);
    constexpr double inf = std::numeric_limits<double>::infinity();
    for (const auto& item : items) {
        budget.poll(scene.at);
        if (item.oval) {
            boxes.push_back(item.oval->box());
        } else {
            Bounds box{inf, inf, -inf, -inf};
            for (const auto& v : item.vertices) {
                budget.poll(scene.at);
                if (v[2] < view.camera.near) {
                    box = {-inf, -inf, inf, inf};
                    break;
                }
                const auto p = view.project(v);
                for (int k = 0; k < 2; ++k) {
                    box[k] = std::min(box[k], p[k]);
                    box[k + 2] = std::max(box[k + 2], p[k]);
                }
            }
            boxes.push_back(box);
        }
    }
    const Tree tree(boxes, budget, scene.at);
    for (auto i : disks) {
        if (tree.overlaps_other(boxes[i], i)) {
            items[i].oval.reset();
            items[i].vertices = local_vertices(scene.shapes[i], view, budget);
        }
    }
    return items;
}

void curve_output(Frame& frame, std::size_t i, const Item& item, const Scene& scene,
                  const Visibility& vis, Budget& budget) {
    const auto& shape = scene.shapes[i];
    const auto& oval = *item.oval;
    const auto arcs = shape.faces.empty()
        ? oval.visible(item.clipped, vis, budget, shape.at) : FULL;
    if (arcs.empty()) return;
    Payload payload;
    if (!scene.orbit && arcs == FULL && !shape.paint_server) {
        payload = oval.attributes(shape.kind, scene.digits);
    } else {
        budget.charge(shape.at, arcs.size(), arcs.size() * 320);
        auto path = oval.path(arcs, scene.digits, budget, shape.at);
        budget.string(shape.at, path.size());
        if (path.empty()) return;
        payload = std::move(path);
    }
    if (!shape.faces.empty())
        frame.entries.push_back({i, Channel::surface, shape.faces.front().second, payload});
    if (!shape.paths.empty())
        frame.entries.push_back({i, Channel::stroke, {}, std::move(payload)});
}

Vec linear(const Matrix& m, const Vec& p) {
    return add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2]));
}

Vec apply_pose(const Matrix& m, const Vec& p, SourceId at) {
    const auto result = add(linear(m, p), m[3]);
    for (double x : result)
        if (!(std::abs(x) <= 1e24))
            throw Failure(ErrorCode::geometry, at, "变换结果超出三维坐标范围");
    return result;
}

// Keep topology and local vertices fixed. All objects move before building
// visibility for this frame, including objects sharing the same group track.
void update(Scene& scene, std::size_t i, Budget& budget) {
    for (const auto& motion : scene.motions) {
        auto& shape = scene.shapes[motion.shape];
        const auto& m = scene.transforms[motion.track][i];
        const auto count = motion.oval ? 3 : motion.rest.size();
        budget.charge(shape.at, count, count * 112);
        shape.vertices.clear();
        if (motion.oval) {
            const auto& src = *motion.oval;
            Oval oval{apply_pose(m,src.center,shape.at),linear(m,src.a),linear(m,src.b)};
            for (int j=0; j<3; ++j)
                if (!(std::abs(oval.center[j])+norm(oval.a[j],oval.b[j]) <= 1e24))
                    throw Failure(ErrorCode::geometry, shape.at, "变换结果超出三维坐标范围");
            shape.oval = oval;
        } else {
            shape.vertices.reserve(count);
            for (const auto& point : motion.rest) {
                budget.poll(shape.at);
                shape.vertices.push_back(apply_pose(m, point, shape.at));
            }
        }
    }
}

// One entry per authored edge, in its original order. Build the incident face
// lists before clipping: a face that disappears edge-on still defines a fold.
struct ContourCache {
    struct Side {
        std::size_t face;
        bool forward;
    };
    std::vector<std::vector<Side>> neighbors;
    std::vector<unsigned char> selected;
    std::vector<Vec> normals;
    bool moving = false;
    bool ready = false;

    void prepare(const Shape& shape, Budget& budget) {
        const auto n = shape.paths.size();
        budget.charge(shape.at, n, n * 144);
        neighbors.resize(n);
        selected.resize(n);
        // UV charts split one model vertex into multiple texture vertices.
        // Restore incidence only for edge classification. Never change the
        // rendered triangles or their independent texture coordinates.
        Strip vertex_ids;
        if (shape.contours.textured) {
            const auto count = shape.vertices.size();
            budget.charge(shape.at, count * std::bit_width(count), count * 112);
            std::map<Vec, std::size_t> positions;
            vertex_ids.reserve(count);
            for (std::size_t i = 0; i < count; ++i) {
                budget.poll(shape.at);
                vertex_ids.push_back(positions.try_emplace(shape.vertices[i], i).first->second);
            }
        }
        auto id = [&](std::size_t i) { return vertex_ids.empty() ? i : vertex_ids[i]; };
        std::map<std::pair<std::size_t, std::size_t>, std::size_t> edges;
        for (std::size_t i = 0; i < n; ++i) {
            budget.poll(shape.at);
            const auto& pair = shape.paths[i];
            edges.emplace(std::minmax(id(pair[0]), id(pair[1])), i);
        }
        for (std::size_t f = 0; f < shape.faces.size(); ++f) {
            const auto& face = shape.faces[f].first;
            budget.charge(shape.at, face.size(), face.size() * 32);
            for (std::size_t k = 0; k < face.size(); ++k) {
                budget.poll(shape.at);
                const auto i = id(face[k]), j = id(face[(k+1) % face.size()]);
                const auto it = edges.find(std::minmax(i, j));
                if (it != edges.end()) neighbors[it->second].push_back({f, i < j});
            }
        }
        if (shape.contours.crease || shape.contours.silhouette) {
            budget.charge(shape.at, shape.faces.size(), shape.faces.size() * sizeof(Vec));
            normals.resize(shape.faces.size());
        }
    }

    void update_normals(const Shape& shape, Budget& budget) {
        for (std::size_t f = 0; f < normals.size(); ++f) {
            const auto& face = shape.faces[f].first;
            const auto& origin = shape.vertices[face[0]];
            Vec best{};
            double length = 0;
            budget.charge(shape.at, face.size());
            for (std::size_t j = 2; j < face.size(); ++j) {
                budget.poll(shape.at);
                const auto v = cross(sub(shape.vertices[face[j-1]], origin),
                                     sub(shape.vertices[face[j]], origin));
                const auto d = norm(v[0], v[1], v[2]);
                if (d > length) {
                    best = v;
                    length = d;
                }
            }
            normals[f] = length > 1e-30 ? mul(best, 1.0 / length) : Vec{};
        }
    }

    bool matches(const Shape& shape, const View& view, std::size_t edge, Budget& budget) const {
        const auto& sides = neighbors[edge];
        const auto& c = shape.contours;
        if (sides.size() < 2) return sides.size() == 1 && (c.border || c.silhouette);
        const auto first = sides.front().face;
        if (c.material) {
            for (const auto& side : sides) {
                budget.poll(shape.at);
                if (c.groups.empty() ? shape.faces[first].second != shape.faces[side.face].second
                                     : c.groups[first] != c.groups[side.face]) return true;
            }
        }
        // Orient each normal with the shared edge rather than assuming that
        // adjacent faces have been wound consistently.
        if (c.silhouette) {
            const auto ray = view.lens.ortho ? view.axes[2]
                : sub(shape.vertices[shape.paths[edge][0]], view.camera.eye);
            const double eps = 1e-12 * norm(ray[0], ray[1], ray[2]);
            bool left = false, right = false;
            for (const auto& side : sides) {
                budget.poll(shape.at);
                const double d = dot(normals[side.face], ray) * (side.forward ? 1 : -1);
                left |= d < -eps;
                right |= d > eps;
            }
            // The incident faces project to the same side of the edge.
            if (left != right) return true;
        }
        if (c.crease) {
            for (std::size_t i = 0; i < sides.size(); ++i) {
                const auto a = sides[i];
                for (std::size_t j = i + 1; j < sides.size(); ++j) {
                    if (sides.size() > 2) budget.charge(shape.at);
                    const auto b = sides[j];
                    const double cosine = dot(normals[a.face], normals[b.face])
                                          * (a.forward == b.forward ? -1 : 1);
                    if (cosine < 1 - 1e-12 && cosine <= c.crease_cosine + 1e-12) return true;
                }
            }
        }
        return false;
    }

    std::span<const unsigned char> select(const Shape& shape, const View& view, Budget& budget) {
        if (ready && !shape.contours.silhouette && !(moving && shape.contours.crease))
            return selected;
        if (!ready || moving) update_normals(shape, budget);
        budget.charge(shape.at, selected.size());
        for (std::size_t i = 0; i < selected.size(); ++i) {
            budget.poll(shape.at);
            selected[i] = matches(shape, view, i, budget);
        }
        ready = true;
        return selected;
    }
};

using ContourCaches = std::map<std::size_t, ContourCache>;

Frame render_frame(Scene& scene, const Camera& camera, Budget& budget, ContourCaches& contours) {
    const auto& lens = scene.lenses.empty() ? scene.lens : scene.lenses[budget.frame];
    const View view(camera, lens, scene.viewport);
    auto items = project_items(scene, view, budget);
    Frame frame;
    std::vector<Face> faces;
    std::int64_t source = 0;
    for (std::size_t i = 0; i < items.size(); ++i) {
        auto& item = items[i];
        const auto& shape = scene.shapes[i];
        const auto at = shape.at;
        if (!shape.faces.empty() || !item.clipped.empty()) frame.continuous = false;
        else if (frame.continuous) {
            for (const auto& v : item.vertices) {
                budget.poll(at);
                if (!view.contains(v)) { frame.continuous = false; break; }
            }
        }
        if (item.oval) {
            source += static_cast<std::int64_t>(shape.faces.size());
            continue;
        }
        item.first = faces.size();
        for (const auto& [indices, color] : shape.faces) {
            budget.charge(at, indices.size(), 256 + 192 * indices.size());
            Polygon loop;
            loop.reserve(indices.size());
            for (auto index : indices) {
                budget.poll(at);
                loop.push_back(item.vertices[index]);
            }
            auto points = view.polygon(loop, budget, at);
            if (auto face = Face::create(std::move(points), faces.size(), color, budget, at)) {
                face->source = source;
                faces.push_back(std::move(*face));
            }
            ++source;
        }
        item.end = faces.size();
    }

    const Visibility vis(faces, budget, scene.at);
    for (std::size_t i = 0; i < items.size(); ++i) {
        const auto& item = items[i];
        const auto& shape = scene.shapes[i];
        const auto at = shape.at;
        budget.poll(at);
        if (item.oval) {
            curve_output(frame, i, item, scene, vis, budget);
            continue;
        }
        if (shape.kind == Kind::point || shape.kind == Kind::text) {
            const auto& p = item.vertices.front();
            if (view.contains(p)) {
                const auto q = view.project(p);
                if (vis.visible(q, at))
                    frame.entries.push_back({i, Channel::anchor, {},
                        Anchor{fmt(q[0], scene.digits), fmt(q[1], scene.digits)}});
            }
            continue;
        }
        // Hash lookup only. Emit distinct fills in first surviving face order,
        // including empty piece lists for completely occluded painted faces.
        std::unordered_map<std::size_t, std::size_t> slots;
        struct Fill { std::size_t color; std::vector<Polygon> pieces; Trace trace; };
        std::vector<Fill> fills;
        for (auto j = item.first; j < item.end; ++j) {
            const auto& face = faces[j];
            if (!face.color) continue;
            auto [pos, fresh] = slots.try_emplace(*face.color, fills.size());
            if (fresh) fills.push_back({*face.color, {}, {}});
            auto& fill = fills[pos->second];
            auto& pieces = fill.pieces;
            auto visible = vis.surface(face, at, scene.orbit ? &fill.trace : nullptr);
            pieces.insert(pieces.end(), std::make_move_iterator(visible.begin()),
                          std::make_move_iterator(visible.end()));
        }
        for (auto& [color, pieces, trace] : fills) {
            auto path = boundary(pieces, scene.digits, budget, at);
            if (!path.empty())
                frame.entries.push_back({i, Channel::surface, color, std::move(path), std::move(trace)});
        }
        if (shape.paths.empty()) continue;
        std::span<const unsigned char> selected;
        if (shape.contours.filter()) selected = contours.at(i).select(shape, view, budget);
        Trace trace, hidden_trace;
        std::string hidden;
        Payload payload = outlines(shape, item.vertices, view, vis, scene.digits,
                                   scene.orbit && frame.continuous, budget, scene.orbit ? &trace : nullptr,
                                   selected, hidden, scene.orbit ? &hidden_trace : nullptr);
        if (!hidden.empty()) {
            budget.string(at, hidden.size());
            frame.entries.push_back({i, Channel::hidden, {}, std::move(hidden), std::move(hidden_trace)});
        }
        if (scene.orbit && std::holds_alternative<Line>(payload)) {
            const auto& line = std::get<Line>(payload);
            payload = "M" + line.a + "L" + line.b;
        }
        if (auto* path = std::get_if<std::string>(&payload)) {
            if (path->empty()) continue;
            budget.string(at, path->size());
        }
        frame.entries.push_back({i, Channel::stroke, {}, std::move(payload), std::move(trace)});
    }
    return frame;
}
} // namespace

Result render_scene(Scene& scene, Budget& budget) {
    Result result;
    ContourCaches contours;
    for (std::size_t i = 0; i < scene.shapes.size(); ++i) {
        const auto& shape = scene.shapes[i];
        if (shape.contours.filter() && !shape.paths.empty())
            contours[i].prepare(shape, budget);
    }
    for (const auto& motion : scene.motions)
        if (auto it = contours.find(motion.shape); it != contours.end()) it->second.moving = true;
    const auto n = scene.orbit ? scene.orbit->rotations.size() : 0;
    for (std::size_t i = 0; i <= n; ++i) {
        budget.frame = i;
        if (!scene.dynamic && i && i == n && std::fmod(scene.orbit->angle, 360.0) == 0.0) {
            result.frame_refs.push_back(0);
            break;
        }
        const auto& base = scene.cameras.empty() ? scene.camera : scene.cameras[i];
        const auto camera = i && scene.orbit->angle != 0.0
            ? orbit(base, scene.orbit->rotations[i - 1]) : base;
        update(scene, i, budget);
        result.frame_refs.push_back(result.frames.size());
        result.frames.push_back(render_frame(scene, camera, budget, contours));
    }
    return result;
}
} // namespace vela3d::core
