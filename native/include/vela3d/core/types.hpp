#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <string>
#include <utility>
#include <variant>
#include <vector>

namespace vela3d::core {
using SourceId = std::size_t;
using Vec = std::array<double, 3>;
using Polygon = std::vector<Vec>;
using Bounds = std::array<double, 4>;
using Plane = std::pair<Vec, double>;
using Interval = std::pair<double, double>;
using Strip = std::vector<std::size_t>;
using Paint = std::optional<std::size_t>;

struct Camera {
    Vec eye, target, up;
    double near, far;
    SourceId at;
};
struct Lens {
    double fx, fy, cx, cy;
    bool ortho;
};
struct Rotation { double sine, cosine; };
struct Orbit {
    double angle;
    std::vector<Rotation> rotations;
};
struct Oval { Vec center, a, b; };
enum class Kind { line, polyline, polygon, mesh, rect, circle, ellipse, point, text };
struct Contours {
    bool silhouette{}, crease{}, material{}, border{}, hidden{}, textured{};
    double crease_cosine{};
    Strip groups;
    bool filter() const { return silhouette || crease || material || border; }
};
struct Geometry {
    Polygon vertices;
    std::optional<Oval> oval;
};
struct Shape : Geometry {
    SourceId at;
    Kind kind;
    std::optional<std::size_t> motion;
    std::vector<std::pair<Strip, Paint>> faces;
    std::vector<Strip> paths;
    bool simple_stroke, round_cap, paint_server;
    Contours contours;
};
using Matrix = std::array<Vec, 4>;
struct Motion {
    std::size_t shape, track;
    Polygon rest;
    std::optional<Oval> oval;
};
struct Scene {
    SourceId at;
    Camera camera;
    Lens lens;
    std::optional<Bounds> viewport;
    std::optional<Orbit> orbit;
    std::vector<Shape> shapes;
    int digits;
    bool dynamic = false;
    std::vector<Camera> cameras;
    std::vector<Lens> lenses;
    std::vector<std::vector<Matrix>> transforms;
    std::vector<Motion> motions;
};

struct Line { std::string a, b; };
using Attributes = std::vector<std::pair<std::string, std::string>>;
struct Anchor { std::string x, y; };
using Payload = std::variant<std::string, Line, Attributes, Anchor>;
enum class Channel { surface, hidden, stroke, anchor };
// Stable input face/edge provenance, independent of compacted frame indices.
using Trace = std::vector<std::array<std::int64_t, 4>>;
struct Entry {
    std::size_t shape;
    Channel kind;
    Paint paint;
    Payload payload;
    Trace trace{};
};
struct Frame {
    bool continuous = true;
    std::vector<Entry> entries;
};
struct Result {
    std::size_t parallel_frames = 0;
    std::vector<Frame> frames;
    std::vector<std::size_t> frame_refs;
};
} // namespace vela3d::core
