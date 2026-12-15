#include "vela3d/core/scene.hpp"
#include "vela3d/core/budget.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>
#include <numbers>
#include <unordered_map>

namespace vela3d::core {
namespace {

using Basis = std::array<Vec, 3>;

double length(const Vec &v) {
    return norm(v[0], v[1], v[2]);
}

Vec linear(const Basis &m, const Vec &p) {
    return add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2]));
}

Rotation rotation(double degrees) {
    return trig(positive_mod(degrees, 360.0) * (std::numbers::pi / 180.0));
}

struct Factors {
    Basis rotation, upper;
};

// QR with positive orientation. The sign of the last scale records reflection.
std::optional<Factors> factors(const Matrix &m) {
    const Vec x = unit_direction(m[0], 0), z = unit_direction(cross(x, m[1]), 0);
    const Vec y = cross(z, x);
    const double sy = dot(y, m[1]), sz = dot(z, m[2]);
    if (sy <= length(m[1]) * 1e-12 || std::abs(sz) <= length(m[2]) * 1e-12)
        return std::nullopt;
    return Factors{{x, y, z}, {Vec{length(m[0]), 0, 0}, Vec{dot(x, m[1]), sy, 0},
                                Vec{dot(x, m[2]), dot(y, m[2]), sz}}};
}

Basis orientation(const Basis &a, const Basis &b, double t) {
    if (a == b) return a;
    // Relative rotation b @ a.T, column by column. Choose a well-conditioned
    // quaternion component even when the angle is almost exactly pi.
    const auto [xx, yx, zx] = linear(b, {a[0][0], a[1][0], a[2][0]});
    const auto [xy, yy, zy] = linear(b, {a[0][1], a[1][1], a[2][1]});
    const auto [xz, yz, zz] = linear(b, {a[0][2], a[1][2], a[2][2]});
    Vec axis;
    double w;
    if (xx + yy + zz > 0) {
        w = 1 + xx + yy + zz;
        axis = {zy - yz, xz - zx, yx - xy};
    } else if (xx >= yy && xx >= zz) {
        w = zy - yz;
        axis = {1 + xx - yy - zz, xy + yx, xz + zx};
    } else if (yy >= zz) {
        w = xz - zx;
        axis = {xy + yx, 1 + yy - xx - zz, yz + zy};
    } else {
        w = yx - xy;
        axis = {xz + zx, yz + zy, 1 + zz - xx - yy};
    }
    const double n = length(axis);
    if (n < 1e-15) return a;
    // Both arcs are equally short at a half-turn. Retain the positive
    // dominant component instead of choosing a sign from roundoff.
    if (std::abs(w) <= 1e-15) w = 0;
    const double degrees = std::atan2(n, std::abs(w)) * (180.0 / std::numbers::pi);
    const auto [s, c] = rotation(2 * degrees * t);
    axis = mul(axis, (w < 0 ? -1.0 : 1.0) / n);
    Basis result;
    for (size_t i = 0; i < a.size(); ++i) {
        const auto &v = a[i];
        result[i] = add(add(mul(v, c), mul(cross(axis, v), s)),
                        mul(axis, dot(axis, v) * (1.0 - c)));
    }
    return result;
}

std::optional<Matrix> matrix(const Matrix &a, const Matrix &b, double t) {
    Matrix out = a;
    if (a[3] != b[3]) out[3] = lerp(a[3], b[3], t);
    if (a[0] == b[0] && a[1] == b[1] && a[2] == b[2]) {
        if (!dot(cross(a[0], a[1]), a[2])) return std::nullopt;
        return out;
    }
    const auto left = factors(a), right = factors(b);
    if (!left || !right || (left->upper[2][2] < 0) != (right->upper[2][2] < 0))
        return std::nullopt;
    const auto basis = orientation(left->rotation, right->rotation, t);
    for (size_t j = 0; j < 3; ++j) {
        out[j] = linear(basis, lerp(left->upper[j], right->upper[j], t));
        for (double x : out[j])
            if (std::abs(x) > 1e24) return std::nullopt;
    }
    return out;
}

py::tuple freeze(const Vec &v) {
    return py::make_tuple(v[0], v[1], v[2]);
}

Camera read_camera(py::handle obj) {
    return {obj.attr("eye").cast<Vec>(), obj.attr("target").cast<Vec>(),
            obj.attr("up").cast<Vec>(), obj.attr("near").cast<double>(),
            obj.attr("far").cast<double>(), obj.attr("at").cast<SourceId>()};
}

py::object freeze(const Camera &camera, py::handle source) {
    return py::type::of(source)(freeze(camera.eye), freeze(camera.target), freeze(camera.up),
                                camera.near, camera.far, source.attr("at"), source.attr("calls"));
}

py::object orbit_camera(py::handle camera, double degrees) {
    return freeze(orbit(read_camera(camera), rotation(degrees)), camera);
}

// Unlike std::lerp, preserve the reference's exact product/add order.
double interpolate(double a, double b, double t) {
    return a * (1.0 - t) + b * t;
}

py::object mix_camera(py::object first, py::object second, double t) {
    if (first.equal(second)) return first;
    const Camera a = read_camera(first), b = read_camera(second);
    const Vec f = unit_direction(sub(a.target, a.eye), a.at);
    const Vec g = unit_direction(sub(b.target, b.eye), b.at);
    if (dot(f, g) <= -1 + 1e-14 || dot(a.up, b.up) <= -1 + 1e-14) return py::none();
    Camera camera{lerp(a.eye, b.eye, t), lerp(a.target, b.target, t),
                  unit_direction(lerp(a.up, b.up, t), a.at), interpolate(a.near, b.near, t),
                  interpolate(a.far, b.far, t), a.at};
    if (camera.near >= camera.far) return py::none();
    // A valid pair of endpoints can still have a degenerate interior basis.
    (void)camera_axes(camera);
    return freeze(camera, first);
}

py::object mix_lens(py::object a, py::object b, double t) {
    if (!a.attr("ortho").equal(b.attr("ortho"))) return py::none();
    auto field = [&](const char *name) {
        return interpolate(a.attr(name).cast<double>(), b.attr(name).cast<double>(), t);
    };
    const double fx = field("fx"), fy = field("fy");
    if (std::min(fx, fy) <= 0) return py::none();
    return py::type::of(a)(fx, fy, field("cx"), field("cy"), a.attr("ortho"));
}

py::object mix(py::object scene, size_t index, double t, double degrees) {
    const py::int_ i(index), j(index + 1);
    const py::object cameras = scene.attr("cameras"), lenses = scene.attr("lenses");
    py::object camera = scene.attr("camera"), lens = scene.attr("lens");
    try {
        if (py::bool_(cameras)) {
            camera = mix_camera(cameras[i], cameras[j], t);
            if (camera.is_none()) return py::none();
        }
        if (py::bool_(lenses)) {
            lens = mix_lens(lenses[i], lenses[j], t);
            if (lens.is_none()) return py::none();
        }
        const py::object shapes = scene.attr("shapes");
        py::tuple matrices(py::len(shapes));
        // Shared group tracks must produce the identical Python tuple, so
        // the subsequent batch packer encodes each motion only once.
        std::unordered_map<PyObject *, py::tuple> shared;
        size_t k = 0;
        for (auto shape : shapes) {
            const py::object track = shape.attr("motion");
            if (track.is_none()) {
                matrices[k++] = py::none();
                continue;
            }
            auto it = shared.find(track.ptr());
            if (it == shared.end()) {
                const auto out = matrix(track[i].cast<Matrix>(), track[j].cast<Matrix>(), t);
                if (!out) return py::none();
                auto columns = py::make_tuple(freeze((*out)[0]), freeze((*out)[1]),
                                              freeze((*out)[2]), freeze((*out)[3]));
                it = shared.emplace(track.ptr(), std::move(columns)).first;
            }
            matrices[k++] = it->second;
        }
        if (degrees) camera = orbit_camera(camera, degrees);
        return py::make_tuple(camera, lens, matrices);
    } catch (const Failure &error) {
        if (error.code != ErrorCode::geometry) throw;
        // No valid intermediate pose. Keep the authored cut.
        return py::none();
    }
}

}  // namespace

void bind_pose(py::module_ &m) {
    m.def("mix", &mix);
    m.def("orbit_camera", &orbit_camera);
}

}  // namespace vela3d::core
