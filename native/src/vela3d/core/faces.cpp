#include "vela3d/core/scene.hpp"
#include "vela3d/core/paths.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <numbers>
#include <optional>

namespace vela3d::core {
namespace {

double length(const Vec &v) { return norm(v[0], v[1], v[2]); }

Vec unit_normal(const Context &ctx, const Vec &n) {
    const double d = length(n);
    if (d < 1e-30 || !std::isfinite(d))
        ctx.error("Degenerate direction vector. Check the view direction, up vector, light direction or face vertices", "E_3D");
    return mul(n, 1 / d);
}

}  // namespace

// Use the strongest corner, keeping the first on ties. A planar polygon
// can have collinear vertices, so the first three points are not sufficient.
Vec face_normal(const Context &ctx, const Polygon &points, Polygon &edges) {
    const size_t count = points.size();
    if (count < 3) ctx.error("A face needs at least three vertices", "E_3D");
    edges.resize(count);
    double size = 0;
    for (size_t i = 0; i < count; ++i) {
        edges[i] = sub(points[(i + 1) % count], points[i]);
        const double d = length(edges[i]);
        if (d < 1e-15) ctx.error("Adjacent face vertices coincide", "E_3D");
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
            ctx.error("Face vertices are not coplanar. Triangulate the face first", "E_3D");
    double turn = 0;
    for (size_t i = 0; i < count; ++i) {
        const auto &a = edges[i], &b = edges[(i + 1) % count];
        const double angle = std::atan2(dot(n, cross(a, b)), dot(a, b));
        if (angle < -1e-9 || std::abs(angle) >= std::numbers::pi - 1e-12)
            ctx.error("Expected a convex face. Split concave faces into triangles", "E_3D");
        turn += angle;
    }
    if (std::abs(turn - 2 * std::numbers::pi) > 1e-6)
        ctx.error("Face vertices form a self-intersecting boundary", "E_3D");
    return n;
}

namespace {

using RGB = std::array<int, 3>;
using Light = std::pair<Vec, double>;

RGB rgb(Context &ctx, const py::str &color,
        const char *invalid = "Directional lighting requires a #rgb or #rrggbb fill") {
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

py::str hex_color(const Vec &rgb) {
    constexpr char hex[] = "0123456789abcdef";
    char result[] = "#000000";
    for (size_t i = 0; i < rgb.size(); ++i) {
        // Python round() resolves exact half steps to the even channel.
        const auto channel = static_cast<int>(round_decimal(rgb[i], 0));
        result[2 * i + 1] = hex[(channel >> 4) & 15];
        result[2 * i + 2] = hex[channel & 15];
    }
    return py::str(result, 7);
}

py::str shade(const RGB &rgb, const Vec &n, const Light &light) {
    const auto &[direction, ambient] = light;
    const double strength = ambient + (1 - ambient) * std::clamp(dot(n, direction), 0.0, 1.0);
    return hex_color({rgb[0] * strength, rgb[1] * strength, rgb[2] * strength});
}

void opaque(Context &ctx, const py::str &fill) {
    const size_t size = py::len(fill);
    if (fill.attr("lower")().equal(py::str("transparent")) ||
        fill.attr("startswith")(py::make_tuple("rgba(", "hsla(")).cast<bool>() ||
        ((size == 5 || size == 9) && PyUnicode_ReadChar(fill.ptr(), 0) == '#'))
        ctx.error("Occluding faces require an opaque fill", "E_3D");
}

Vec cofactor(Context &ctx, const Matrix &m, const Vec &n) {
    // Cofactors preserve reflected winding and non-uniform scale.
    const auto x = mul(cross(m[1], m[2]), n[0]);
    const auto y = mul(cross(m[2], m[0]), n[1]);
    const auto z = mul(cross(m[0], m[1]), n[2]);
    return unit_normal(ctx, add(add(x, y), z));
}

template<class Sample>
py::object color_track(size_t count, py::dict &colors, Sample sample) {
    py::tuple values(count);
    bool constant = true;
    for (size_t i = 0; i < count; ++i) {
        try {
            values[i] = sample(i);
            if (i && constant) constant = values[0].equal(values[i]);
        } catch (py::error_already_set &exc) {
            if (exc.matches(py::module_::import("vela.model").attr("VelaError")))
                exc.value().attr("frame") = i;
            throw;
        }
    }
    if (constant) return values[0];
    if (!colors.contains(values))
        colors[values] = py::module_::import("vela.spatial_motion").attr("ColorTrack")(values);
    return colors[values];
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

        auto color = color_track(count, colors, [&](size_t i) {
            const auto current = poses.empty() ? n : cofactor(ctx, poses.at(i), n);
            // The first cofactor and the track budget precede fill checks.
            if (!channels) {
                opaque(ctx, fill);
                channels = rgb(ctx, fill);
            }
            return shade(*channels, current, samples.empty() ? light : samples.at(i));
        });
        palette[key] = color;
        return color;
    }
};

struct FacePaint {
    py::str fill;
    bool hidden;
    std::optional<Light> light;
    std::optional<RGB> channels;
    std::optional<Track> track;

    FacePaint(Context &ctx, const py::object &shape, const py::object &scene)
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

Vec color_bytes(Context &ctx, const py::str &color) {
    const auto c = rgb(ctx, color, "Lights and materials require #rgb or #rrggbb colors");
    return {double(c[0]), double(c[1]), double(c[2])};
}

Vec direction_or_zero(const Vec &v) {
    const double d = length(v);
    return d > 1e-30 ? mul(v, 1 / d) : Vec{};
}

struct Material {
    py::str fill;
    Vec base{}, specular{}, emissive{};
    double shininess = 32;

    Material(Context &ctx, const py::dict &fields, const py::str &fallback, bool lit)
        : fill(fields.contains("fill") ? fields["fill"].cast<py::str>() : fallback) {
        opaque(ctx, fill);
        if (fields.contains("emissive"))
            emissive = color_bytes(ctx, fields["emissive"].cast<py::str>());
        if (fields.contains("specular")) {
            const py::object value = fields["specular"];
            if (PyUnicode_Check(value.ptr())) specular = color_bytes(ctx, value.cast<py::str>());
            else specular.fill(value.cast<double>() * 255);
        }
        if (fields.contains("shininess")) shininess = fields["shininess"].cast<double>();
        if (lit || emissive != Vec{}) base = color_bytes(ctx, fill);
    }
};

struct Lamp {
    bool point;
    Vec vector, color;
    double decay;
};

struct Rig {
    Vec ambient{};
    std::vector<Lamp> lamps;

    // Preserve the original ambient fraction when a material is used with !light.
    explicit Rig(const Light &light) {
        const auto &[direction, value] = light;
        ambient.fill(value);
        lamps.push_back({false, direction, {1 - value, 1 - value, 1 - value}, 0});
    }

    Rig(Context &ctx, py::handle sources) {
        ctx.charge(2 * py::len(sources), 96 * py::len(sources));
        for (auto item : sources) {
            const auto fields = item.cast<py::dict>();
            const auto kind = fields["type"].cast<std::string>();
            const double intensity = fields.contains("intensity") ? fields["intensity"].cast<double>() : 1;
            Vec color = fields.contains("color") ? color_bytes(ctx, fields["color"].cast<py::str>())
                                                  : Vec{255, 255, 255};
            for (auto &v : color) v = v / 255 * intensity;
            if (kind == "ambient") {
                ambient = add(ambient, color);
                continue;
            }
            const bool point = kind == "point";
            auto v = fields[point ? "position" : "direction"].cast<Vec>();
            if (!point) v = unit_normal(ctx, v);
            lamps.push_back({point, v, color, fields.contains("decay") ? fields["decay"].cast<double>() : 0});
        }
    }
};

struct Viewer {
    Vec eye{};
    bool ortho = false;
};

py::str illuminate(const Material &mat, const Rig &rig, const Vec &n,
                   const Vec &center, const Viewer &camera) {
    Vec diffuse = rig.ambient, shine{};
    Vec view{};
    if (mat.specular != Vec{})
        view = direction_or_zero(camera.ortho ? camera.eye : sub(camera.eye, center));
    const bool facing = dot(n, view) > 0;
    for (const auto &lamp : rig.lamps) {
        Vec l = lamp.vector;
        double power = 1;
        if (lamp.point) {
            l = sub(l, center);
            const double distance = length(l);
            if (distance <= 1e-30) continue;
            l = mul(l, 1 / distance);
            if (lamp.decay && distance > 1) power = std::pow(distance, -lamp.decay);
        }
        const double cosine = std::clamp(dot(n, l), 0.0, 1.0);
        if (!cosine) continue;
        diffuse = add(diffuse, mul(lamp.color, power * cosine));
        if (facing) {
            const Vec half = direction_or_zero(add(l, view));
            const double h = std::clamp(dot(n, half), 0.0, 1.0);
            shine = add(shine, mul(lamp.color, power * std::pow(h, mat.shininess)));
        }
    }
    Vec color{};
    for (size_t i = 0; i < 3; ++i)
        color[i] = std::clamp(mat.base[i] * diffuse[i] + mat.specular[i] * shine[i]
                              + mat.emissive[i], 0.0, 255.0);
    return hex_color(color);
}

// Read descriptors once per shape. Lighting depends on the world-space
// center as well as the normal, so parallel faces cannot share a normal-only
// cache. Equal *finished* color tracks are still interned across shapes.
struct SurfacePaint {
    std::vector<Material> materials;
    std::vector<size_t> groups;
    std::vector<Matrix> poses;
    std::vector<Viewer> viewers;
    std::vector<Rig> rigs;
    py::dict colors;
    Count light_steps = 0;
    size_t frames = 1;
    bool hidden = false;

    SurfacePaint(Context &ctx, const py::object &scene, const py::object &shape)
        : colors(scene.attr("colors")) {
        const py::str fill = shape.attr("style").attr("get")("fill", "#000");
        hidden = fill.equal(py::str("none"));
        if (hidden) return;

        const auto sources = py::getattr(scene, "sources", py::none());
        const auto tracks = py::getattr(scene, "source_tracks", py::none());
        const py::object light = scene.attr("light"), lights = scene.attr("lights");
        if (!tracks.is_none()) {
            for (auto frame : tracks) rigs.emplace_back(ctx, frame);
        } else if (!sources.is_none()) {
            rigs.emplace_back(ctx, sources);
        } else if (!lights.is_none()) {
            for (auto entry : lights) rigs.emplace_back(entry.cast<Light>());
        } else if (!light.is_none()) {
            rigs.emplace_back(light.cast<Light>());
        }
        const py::object fields = shape.attr("materials");
        if (fields.is_none()) materials.emplace_back(ctx, py::dict(), fill, !rigs.empty());
        else {
            ctx.charge(py::len(fields), 128 * py::len(fields));
            for (auto row : fields) materials.emplace_back(ctx, row.cast<py::dict>(), fill, !rigs.empty());
        }
        const py::object ids = shape.attr("groups");
        if (!ids.is_none() && materials.size() > 1) {
            ctx.charge(py::len(ids), 8 * py::len(ids));
            for (auto id : ids) {
                const double index = id.cast<double>();
                if (!(index >= 0 && index < materials.size() && std::trunc(index) == index))
                    ctx.error("Material index in groups is out of range", "E_3D");
                groups.push_back(static_cast<size_t>(index));
            }
        }
        if (rigs.empty()) return;
        bool direct = false;
        for (const auto &rig : rigs) {
            direct |= !rig.lamps.empty();
            light_steps += 4 + 8 * Count(rig.lamps.size());
        }
        const bool glossy = direct && std::any_of(materials.begin(), materials.end(),
            [](const Material &m) { return m.specular != Vec{}; });
        const py::object motion = shape.attr("motion");
        const py::object clock = scene.attr("orbit");
        const bool moving_eye = glossy && !clock.is_none() &&
            (!scene.attr("cameras").is_none() || !scene.attr("lenses").is_none() ||
             clock.attr("angle").cast<double>() != 0);
        if (rigs.size() > 1 || (direct && !motion.is_none()) || moving_eye)
            frames = clock.attr("samples").cast<size_t>() + 1;
        if (rigs.size() == 1) light_steps *= frames;
        if (direct && !motion.is_none()) poses = motion.cast<std::vector<Matrix>>();
        if (glossy) {
            const size_t count = moving_eye ? frames : 1;
            ctx.charge(8 * count, 64 * count);
            for (size_t i = 0; i < count; ++i) {
                // Reuse the exact camera poses and time mapping of projection.
                const auto pose = scene.attr("pose")(i).cast<py::tuple>();
                const bool ortho = pose[1].attr("ortho").cast<bool>();
                const Vec eye = pose[0].attr("eye").cast<Vec>();
                viewers.push_back({ortho ? sub(eye, pose[0].attr("target").cast<Vec>()) : eye, ortho});
            }
        }
    }

    py::object color(Context &ctx, size_t face, const Vec &n, const Vec &center) {
        if (hidden) return py::none();
        const auto &mat = materials.at(groups.empty() ? 0 : groups.at(face));
        if (rigs.empty()) {
            if (mat.emissive == Vec{}) return mat.fill;
            Vec value = add(mat.base, mat.emissive);
            for (auto &v : value) v = std::min(v, 255.0);
            return hex_color(value);
        }
        ctx.charge(light_steps, 96 * frames);
        auto sample = [&](size_t i) {
            Vec normal = n, p = center;
            if (!poses.empty()) {
                const auto &m = poses.at(i);
                normal = cofactor(ctx, m, n);
                p = add(add(add(mul(m[0], center[0]), mul(m[1], center[1])),
                            mul(m[2], center[2])), m[3]);
            }
            const auto &rig = rigs.at(rigs.size() == 1 ? 0 : i);
            const auto view = viewers.empty() ? Viewer{} : viewers.at(viewers.size() == 1 ? 0 : i);
            return illuminate(mat, rig, normal, p, view);
        };
        if (frames == 1) return sample(0);
        return color_track(frames, colors, sample);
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
    Vec center{};
    Polygon vertices, points, edges;
    if (!shape.attr("oval").is_none()) {
        const auto axes = shape.attr("oval").cast<std::array<Vec, 3>>();
        center = axes[0];
        oval = unit_normal(ctx, cross(axes[1], axes[2]));
    } else {
        vertices = shape.attr("vertices").cast<Polygon>();
    }
    std::optional<FacePaint> paint;
    std::optional<SurfacePaint> surface;
    const bool extended = !py::getattr(scene, "sources", py::none()).is_none() ||
                          !shape.attr("materials").is_none();
    for (auto face : indices) {
        Vec n;
        if (oval) {
            n = *oval;
        } else {
            ctx.charge(py::len(face), 128);
            points.clear();
            for (auto index : face) points.push_back(vertices.at(index.cast<size_t>()));
            n = face_normal(ctx, points, edges);
        }
        // As in the interpreter, a bad first face takes priority over a bad fill.
        py::object color;
        if (extended) {
            if (!surface) surface.emplace(ctx, scene, shape);
            if (!oval) {
                center = {};
                for (const auto &p : points) center = add(center, p);
                center = mul(center, 1.0 / points.size());
            }
            color = surface->color(ctx, result.size(), n, center);
        } else {
            if (!paint) paint.emplace(ctx, shape, scene);
            color = paint->color(ctx, n);
        }
        if (texture) color = texture->channel(ctx, color);
        result.append(py::make_tuple(face, color));
    }
    return result;
}

}  // namespace vela3d::core
