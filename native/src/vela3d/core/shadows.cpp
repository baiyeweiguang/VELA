#include "vela3d/core/scene.hpp"
#include "vela3d/core/budget.hpp"
#include "vela3d/core/paths.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>
#include <numbers>
#include <unordered_set>

namespace vela3d::core {
namespace {

struct Light {
    Vec value;
    bool point;
    Vec towards(const Vec &p) const { return point ? sub(value, p) : value; }
};

std::vector<Light> lights(const Context &ctx, py::object scene, py::int_ frame) {
    std::vector<Light> result;
    const py::object tracks = scene.attr("source_tracks");
    py::object sources = scene.attr("sources");
    if (!tracks.is_none()) sources = tracks[frame];
    bool direct = false;
    if (!sources.is_none()) {
        const Count count = py::len(sources);
        ctx.charge(2 * count, 96 * count);
        for (auto item : sources) {
            const auto source = item.cast<py::dict>();
            const auto kind = source["type"].cast<std::string>();
            if (kind == "ambient") continue;
            direct = true;
            if (source.contains("intensity") && !source["intensity"].cast<double>()) continue;
            if (source.contains("color")) {
                const auto color = source["color"].cast<std::string_view>();
                if (color == "#000" || color == "#000000") continue;
            }
            const bool point = kind == "point";
            result.push_back({source[point ? "position" : "direction"].cast<Vec>(), point});
        }
    } else {
        const py::object poses = scene.attr("lights");
        py::object light = scene.attr("light");
        if (!poses.is_none()) light = poses[frame];
        if (!light.is_none()) {
            direct = true;
            const auto [direction, ambient] = light.cast<std::pair<Vec, double>>();
            if (ambient < 1) result.push_back({direction, false});
        }
    }
    if (!direct) ctx.error("Shadows require a directional or point light", "E_3D");
    return result;
}

struct Face {
    size_t index;
    Py_ssize_t at;
    Polygon points;
    Vec normal;
};

Polygon vertices(const Context &ctx, py::handle shape, py::int_ frame) {
    const py::object data = shape.attr("vertices"), oval = shape.attr("oval");
    Polygon points;
    if (oval.is_none()) {
        const Count n = py::len(data);
        ctx.charge(n, n * 96);
        points = data.cast<Polygon>();
    } else {
        // Use the same fallback perimeter as the visibility kernel.
        constexpr size_t n = 64;
        ctx.charge(n, n * 128);
        const auto [center, a, b] = oval.cast<std::array<Vec, 3>>();
        points.reserve(n);
        for (size_t i = 0; i < n; ++i) {
            const double t = 2 * std::numbers::pi * i / n;
            points.push_back(add(center, add(mul(a, std::cos(t)), mul(b, std::sin(t)))));
        }
    }
    const py::object motion = shape.attr("motion");
    if (!motion.is_none()) {
        const auto m = motion[frame].cast<Matrix>();
        for (auto &p : points) {
            p = add(add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2])), m[3]);
            for (const double x : p)
                if (!(std::abs(x) <= 1e24)) ctx.error("Transformed coordinates exceed the 3D coordinate range", "E_3D");
        }
    }
    return points;
}

// Clip a convex receiver, retaining its winding and the points on each plane.
template <typename Distance>
bool clip(Polygon &poly, Polygon &next, Distance distance) {
    next.clear();
    Vec a = poly.back();
    double da = distance(a);
    for (const auto &b : poly) {
        const double db = distance(b);
        if ((da < 0 && db > 0) || (da > 0 && db < 0))
            next.push_back(lerp(a, b, da / (da - db)));
        if (db >= 0) next.push_back(b);
        a = b;
        da = db;
    }
    poly.swap(next);
    return poly.size() >= 3;
}

bool grazing(const Vec &normal, const Vec &direction) {
    return std::abs(dot(normal, direction)) <= 1e-13 * norm(direction[0], direction[1], direction[2]);
}

// Intersect the receiver with the shadow volume. There is no division by
// light-space depth, even if the caster straddles a point light's horizon.
Polygon shadow(const Context &ctx, const Face &receiver, const Face &caster,
               const Light &light, const View &view) {
    const auto &origin = caster.points.front();
    const Vec direction = light.towards(origin);
    if (grazing(caster.normal, direction) ||
        grazing(receiver.normal, light.towards(receiver.points.front()))) return {};
    const double side = dot(caster.normal, direction) < 0 ? -1.0 : 1.0;
    // A convex polygon grows by at most one vertex at each cut.
    const Count cuts = caster.points.size() + 1 + view.planes.size();
    const Count capacity = receiver.points.size() + cuts;
    ctx.charge(cuts * capacity, 128 * capacity);
    Polygon poly = receiver.points, next;
    // Only points beyond the blocker, never the blocker plane itself.
    const Vec away = mul(caster.normal, -side);
    auto behind = [&](const Vec &p) { return dot(away, sub(p, origin)); };
    bool separated = false;
    for (const auto &p : poly) {
        const auto d = sub(p, origin);
        if (behind(p) > 1e-13 * norm(d[0], d[1], d[2])) {
            separated = true;
            break;
        }
    }
    if (!separated || !clip(poly, next, behind)) return {};
    auto a = caster.points.back();
    for (const auto &b : caster.points) {
        // This plane contains the edge and either the lamp or the light
        // direction. Reverse all half-spaces together for a back-facing face.
        const auto inward = mul(cross(light.towards(a), sub(b, a)), side);
        if (!clip(poly, next, [&](const Vec &p) { return dot(inward, sub(p, a)); }))
            return {};
        a = b;
    }
    for (auto &p : poly) p = view.local(p);
    for (const auto &[normal, offset] : view.planes)
        if (!clip(poly, next, [&](const Vec &p) { return dot(normal, p) + offset; }))
            return {};
    for (auto &p : poly) p = view.project(p);
    return poly;
}

// A single nonzero-fill path paints overlapping silhouettes once, including
// overlaps between distinct casters or opposite faces of a closed mesh.
std::string contour(Polygon poly, int digits) {
    for (auto &p : poly)
        p = {round_decimal(p[0], digits), round_decimal(p[1], digits), 0};
    poly.erase(std::unique(poly.begin(), poly.end()), poly.end());
    if (poly.size() < 3) return {};
    if (poly.front() == poly.back()) poly.pop_back();
    double area = 0;
    for (size_t j = 2; j < poly.size(); ++j)
        area += cross(sub(poly[j - 1], poly[0]), sub(poly[j], poly[0]))[2];
    if (area == 0) return {};
    if (area < 0) std::reverse(poly.begin(), poly.end());
    std::rotate(poly.begin(), std::min_element(poly.begin(), poly.end()), poly.end());
    std::string path;
    for (const auto &p : poly) {
        path += path.empty() ? 'M' : 'L';
        path += xy(p, digits);
    }
    return path + 'Z';
}

py::dict shadow_paths(py::object vm, py::object scene, py::int_ frame,
                      py::object camera, py::object lens) {
    Context ctx{vm, scene.attr("at").cast<Py_ssize_t>()};
    const auto sources = lights(ctx, scene, frame);
    if (sources.empty()) return {};
    const int digits = vm.attr("projection_digits").cast<int>();
    const Camera cam{camera.attr("eye").cast<Vec>(), camera.attr("target").cast<Vec>(),
                     camera.attr("up").cast<Vec>(), camera.attr("near").cast<double>(),
                     camera.attr("far").cast<double>(), camera.attr("at").cast<SourceId>()};
    const Lens optics{lens.attr("fx").cast<double>(), lens.attr("fy").cast<double>(),
                      lens.attr("cx").cast<double>(), lens.attr("cy").cast<double>(),
                      lens.attr("ortho").cast<bool>()};
    std::vector<Face> receivers, casters;
    const py::list shapes = scene.attr("shapes");
    Polygon edges;
    for (size_t i = 0; i < shapes.size(); ++i) {
        const py::object shape = shapes[i];
        const bool cast = shape.attr("shadow").cast<bool>();
        const bool receive = shape.attr("receiver").cast<bool>();
        if (!cast && !receive) continue;
        ctx.at = shape.attr("at").cast<Py_ssize_t>();
        const auto points = vertices(ctx, shape, frame);
        for (auto face : shape.attr("faces")) {
            const auto indices = face.cast<py::tuple>()[0].cast<py::sequence>();
            const Count count = indices.size();
            ctx.charge(4 * count, 192 + 96 * count);
            Polygon loop;
            loop.reserve(indices.size());
            for (auto index : indices) loop.push_back(points.at(index.cast<size_t>()));
            const auto normal = face_normal(ctx, loop, edges);
            if (receive) receivers.push_back({i, ctx.at, loop, normal});
            if (cast) casters.push_back({i, ctx.at, std::move(loop), normal});
        }
    }
    py::dict paths;
    try {
        const View view(cam, optics, scene.attr("viewport").cast<std::optional<Bounds>>());
        for (const auto &receiver : receivers) {
            ctx.at = receiver.at;
            ctx.charge(casters.size() * sources.size());
            py::list pieces;
            std::unordered_set<std::string> seen;
            for (const auto &caster : casters) {
                if (caster.index == receiver.index) continue;
                for (const auto &light : sources) {
                    auto path = contour(shadow(ctx, receiver, caster, light, view), digits);
                    if (!path.empty() && seen.insert(path).second) pieces.append(path);
                }
            }
            if (pieces.size())
                paths[py::int_(receiver.index)] = vm.attr("build_string")(pieces, ctx.at);
        }
    } catch (const Failure &error) {
        Context{vm, static_cast<Py_ssize_t>(error.at)}.error(error.what(), "E_3D");
    }
    return paths;
}

}  // namespace

void bind_shadows(py::module_ &m) {
    m.def("shadow_paths", &shadow_paths);
}

}  // namespace vela3d::core
