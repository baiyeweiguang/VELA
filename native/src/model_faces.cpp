#include "vela3d/model.hpp"
#include "vela3d/paths.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <numbers>
#include <optional>

namespace vela3d::model {
namespace {

double length(const Vec &v) { return norm(v[0], v[1], v[2]); }

Vec unit_normal(Context &ctx, const Vec &n) {
    const double d = length(n);
    if (d < 1e-30 || !std::isfinite(d))
        ctx.error("方向向量退化，请检查视线、up、光向量或面顶点", "E_3D");
    return mul(n, 1 / d);
}

// Use the strongest corner, keeping the first on ties. A planar polygon
// can have collinear vertices, so the first three points are not sufficient.
Vec normal(Context &ctx, const Polygon &points, Polygon &edges) {
    const size_t count = points.size();
    if (count < 3) ctx.error("面至少需要三个顶点", "E_3D");
    edges.resize(count);
    double size = 0;
    for (size_t i = 0; i < count; ++i) {
        edges[i] = sub(points[(i + 1) % count], points[i]);
        const double d = length(edges[i]);
        if (d < 1e-15) ctx.error("面含重合的相邻顶点", "E_3D");
        size = std::max(size, d);
    }

    Vec n{};
    double largest = -1;
    for (size_t i = 0; i < count; ++i) {
        const auto corner = cross(edges[i], edges[(i + 1) % count]);
        const double square = dot(corner, corner);
        if (square > largest) {
            largest = square;
            n = corner;
        }
    }
    n = unit_normal(ctx, n);
    if (count == 3) return n;

    for (const auto &point : points)
        if (std::abs(dot(n, sub(point, points.front()))) > size * 1e-8)
            ctx.error("面顶点不共面，请先三角化", "E_3D");
    double turn = 0;
    for (size_t i = 0; i < count; ++i) {
        const auto &a = edges[i], &b = edges[(i + 1) % count];
        const double angle = std::atan2(dot(n, cross(a, b)), dot(a, b));
        if (angle < -1e-9 || std::abs(angle) >= std::numbers::pi - 1e-12)
            ctx.error("需要凸面，请将凹面拆成三角形", "E_3D");
        turn += angle;
    }
    if (std::abs(turn - 2 * std::numbers::pi) > 1e-6)
        ctx.error("面顶点顺序自交", "E_3D");
    return n;
}

using RGB = std::array<int, 3>;
using Light = std::pair<Vec, double>;

RGB rgb(Context &ctx, const py::str &color) {
    constexpr auto invalid = "方向光需要 #rgb 或 #rrggbb 填色";
    const size_t size = py::len(color);
    if ((size != 4 && size != 7) || PyUnicode_ReadChar(color.ptr(), 0) != '#')
        ctx.error(invalid, "E_3D");
    auto digit = [&](size_t index) -> int {
        const auto c = PyUnicode_ReadChar(color.ptr(), index);
        if (c >= '0' && c <= '9') return c - '0';
        if (c >= 'A' && c <= 'F') return c - 'A' + 10;
        if (c >= 'a' && c <= 'f') return c - 'a' + 10;
        ctx.error(invalid, "E_3D");
    };
    RGB channels;
    for (size_t i = 0; i < channels.size(); ++i)
        channels[i] = size == 4 ? 17 * digit(i + 1) : 16 * digit(2 * i + 1) + digit(2 * i + 2);
    return channels;
}

py::str shade(const RGB &rgb, const Vec &n, const Light &light) {
    const auto &[direction, ambient] = light;
    const double strength = ambient + (1 - ambient) * std::clamp(dot(n, direction), 0.0, 1.0);
    constexpr char hex[] = "0123456789abcdef";
    char result[] = "#000000";
    for (size_t i = 0; i < rgb.size(); ++i) {
        // Python round() resolves exact half steps to the even channel.
        const auto channel = static_cast<int>(round_decimal(rgb[i] * strength, 0));
        result[2 * i + 1] = hex[(channel >> 4) & 15];
        result[2 * i + 2] = hex[channel & 15];
    }
    return py::str(result, 7);
}

void opaque(Context &ctx, const py::str &fill) {
    const size_t size = py::len(fill);
    if (fill.attr("lower")().equal(py::str("transparent")) ||
        fill.attr("startswith")(py::make_tuple("rgba(", "hsla(")).cast<bool>() ||
        ((size == 5 || size == 9) && PyUnicode_ReadChar(fill.ptr(), 0) == '#'))
        ctx.error("遮挡面需要不透明填色", "E_3D");
}

// Keep scene.palette and scene.colors shared with other shapes, including
// Python-painted panels. Identical motion, normals and fills pay only once.
struct Track {
    py::object motion, lights, motion_id;
    py::dict palette, colors;
    size_t count;
    std::vector<Matrix> poses;
    std::vector<Light> samples;

    Track(const py::object &scene, const py::object &frames, const py::object &sources)
        : motion(frames), lights(sources),
          motion_id(py::module_::import("builtins").attr("id")(motion)),
          palette(scene.attr("palette")), colors(scene.attr("colors")),
          count(scene.attr("orbit").attr("samples").cast<size_t>() + 1) {}

    py::object evaluate(Context &ctx, const Vec &n, const py::str &fill,
                        std::optional<RGB> &channels, const Light &light) {
        auto key = py::make_tuple(motion_id, py::make_tuple(n[0], n[1], n[2]), fill);
        if (palette.contains(key)) return palette[key];
        ctx.charge(4 * Count(count), 96 * Count(count));
        if (poses.empty() && !motion.is_none()) poses = motion.cast<std::vector<Matrix>>();
        if (samples.empty() && !lights.is_none()) samples = lights.cast<std::vector<Light>>();

        py::tuple values(count);
        bool constant = true;
        for (size_t i = 0; i < count; ++i) {
            try {
                Vec current = n;
                if (!poses.empty()) {
                    // Cofactors preserve reflected winding and non-uniform scale.
                    const auto &m = poses.at(i);
                    const auto x = mul(cross(m[1], m[2]), n[0]);
                    const auto y = mul(cross(m[2], m[0]), n[1]);
                    const auto z = mul(cross(m[0], m[1]), n[2]);
                    current = unit_normal(ctx, add(add(x, y), z));
                }
                // The first cofactor and the track budget precede fill checks.
                if (!channels) {
                    opaque(ctx, fill);
                    channels = rgb(ctx, fill);
                }
                values[i] = shade(*channels, current, samples.empty() ? light : samples.at(i));
                if (i && constant) constant = values[0].equal(values[i]);
            } catch (py::error_already_set &exc) {
                if (exc.matches(py::module_::import("vela.model").attr("VelaError")))
                    exc.value().attr("frame") = i;
                throw;
            }
        }
        py::object color = values[0];
        if (!constant) {
            if (!colors.contains(values))
                colors[values] = py::module_::import("vela.spatial_motion").attr("ColorTrack")(values);
            color = colors[values];
        }
        palette[key] = color;
        return color;
    }
};

struct Paint {
    py::str fill;
    bool hidden;
    std::optional<Light> light;
    std::optional<RGB> channels;
    std::optional<Track> track;

    Paint(Context &ctx, const py::object &shape, const py::object &scene)
        : fill(shape.attr("style").attr("get")("fill", "#000")),
          hidden(fill.equal(py::str("none"))) {
        if (hidden) return;
        const py::object value = scene.attr("light");
        if (!value.is_none()) {
            light = value.cast<Light>();
            const py::object motion = shape.attr("motion"), lights = scene.attr("lights");
            if (!motion.is_none() || !lights.is_none()) {
                track.emplace(scene, motion, lights);
                return;
            }
        }
        opaque(ctx, fill);
        if (light) channels = rgb(ctx, fill);
    }

    py::object color(Context &ctx, const Vec &n) {
        if (hidden) return py::none();
        if (!light) return fill;
        if (track) return track->evaluate(ctx, n, fill, channels, *light);
        return shade(*channels, n, *light);
    }
};

// A UV triangle needs its own clip channel even when two faces have the
// same paint. Give each a distinct ColorTrack, sharing only its values.
struct Texture {
    py::object track = py::module_::import("vela.spatial_motion").attr("ColorTrack");
    py::dict constants;
    size_t count;

    explicit Texture(const py::object &scene) {
        const py::object orbit = scene.attr("orbit");
        count = orbit.is_none() ? 1 : orbit.attr("samples").cast<size_t>() + 1;
    }

    py::object channel(Context &ctx, const py::object &color) {
        if (py::isinstance(color, track)) return track(color.attr("values"));
        if (!constants.contains(color)) {
            ctx.charge(count, 8 * Count(count));
            py::tuple values(count);
            for (size_t i = 0; i < count; ++i) values[i] = color;
            constants[color] = values;
        }
        return track(constants[color]);
    }
};

}  // namespace

py::list painted_faces(Context &ctx, py::object scene, py::object shape, py::iterable indices) {
    py::list result;
    std::optional<Texture> texture;
    if (!shape.attr("panel").is_none() && shape.attr("kind").cast<std::string>() == "mesh")
        texture.emplace(scene);

    std::optional<Vec> oval;
    Polygon vertices, points, edges;
    if (!shape.attr("oval").is_none()) {
        const auto axes = shape.attr("oval").cast<std::array<Vec, 3>>();
        oval = unit_normal(ctx, cross(axes[1], axes[2]));
    } else {
        vertices = shape.attr("vertices").cast<Polygon>();
    }
    std::optional<Paint> paint;
    for (auto face : indices) {
        Vec n;
        if (oval) {
            n = *oval;
        } else {
            ctx.charge(py::len(face), 128);
            points.clear();
            for (auto index : face) points.push_back(vertices.at(index.cast<size_t>()));
            n = normal(ctx, points, edges);
        }
        // As in the interpreter, a bad first face takes priority over a bad fill.
        if (!paint) paint.emplace(ctx, shape, scene);
        py::object color = paint->color(ctx, n);
        if (texture) color = texture->channel(ctx, color);
        result.append(py::make_tuple(face, color));
    }
    return result;
}

}  // namespace vela3d::model
