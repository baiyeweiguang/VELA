#include "vela3d/core/scene.hpp"
#include "vela3d/core/exact.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>
#include <limits>
#include <numbers>

namespace vela3d::core {
namespace {

constexpr Matrix identity{{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}, {0, 0, 0}}};

bool invertible(const Vec &x, const Vec &y, const Vec &z) {
    // A conservative error bound for six products, two factors and two
    // additions per term. The floor covers a subnormal intermediate times
    // a component as large as 1e24. Never reject based on a tolerance.
    auto largest = [](const Vec &v) {
        return std::max({std::abs(v[0]), std::abs(v[1]), std::abs(v[2])});
    };
    const double scale = largest(x) * largest(y) * largest(z);
    if (std::abs(dot(cross(x, y), z)) >
        std::max(1e-280, 64 * std::numeric_limits<double>::epsilon() * scale)) return true;
    ExactSum<3> det;
    for (unsigned i = 0; i < 3; ++i) {
        const auto j = (i + 1) % 3, k = (i + 2) % 3;
        det.add_product(x[i], y[j], z[k], 1);
        det.add_product(x[i], y[k], z[j], -1);
    }
    return det.sign() != 0;
}

Matrix affine(const Context &ctx, py::handle value) {
    // Type/length diagnostics precede individual numeric range checks.
    constexpr auto invalid = "A 3D transform matrix requires 16 numbers in column-major order";
    if ((!PyList_Check(value.ptr()) && !PyTuple_Check(value.ptr())) || py::len(value) != 16)
        ctx.error(invalid, "E_3D");
    std::array<double, 16> data;
    const bool tuple = PyTuple_Check(value.ptr());
    for (size_t i = 0; i < data.size(); ++i) {
        PyObject *item = tuple ? PyTuple_GET_ITEM(value.ptr(), i) : PyList_GET_ITEM(value.ptr(), i);
        if (!PyFloat_Check(item)) ctx.error(invalid, "E_3D");
        data[i] = PyFloat_AS_DOUBLE(item);
    }
    for (double v : data)
        if (!(std::abs(v) <= 1e24))
            ctx.error("3D parameters must be finite numbers with absolute value at most 1e24", "E_3D");
    if (data[3] != 0 || data[7] != 0 || data[11] != 0 || data[15] != 1)
        ctx.error("The last row of a 3D affine matrix must be 0 0 0 1. Perspective transforms are unsupported", "E_3D");
    Matrix m;
    for (size_t i = 0; i < 4; ++i)
        std::copy_n(data.begin() + 4 * i, 3, m[i].begin());
    if (!invertible(m[0], m[1], m[2])) ctx.error("3D affine matrix is not invertible", "E_3D");
    return m;
}

Vec linear(const Matrix &m, const Vec &p) {
    return add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2]));
}

Vec translated(const Context &ctx, const Matrix &m, const Vec &p) {
    const Vec result = add(linear(m, p), m[3]);
    for (double v : result)
        if (!(std::abs(v) <= 1e24)) ctx.error("Transformed coordinates exceed the 3D coordinate range", "E_3D");
    return result;
}

void validate_linear(const Context &ctx, const Matrix &m) {
    for (size_t i = 0; i < 3; ++i)
        for (double v : m[i])
            if (!(std::abs(v) <= 1e24)) ctx.error("Transform matrix is out of range", "E_3D");
}

Matrix product(const Context &ctx, const Matrix &parent, const Matrix &local) {
    Matrix result;
    for (size_t i = 0; i < 3; ++i) result[i] = linear(parent, local[i]);
    validate_linear(ctx, result);
    result[3] = translated(ctx, parent, local[3]);
    return result;
}

void rotate(Matrix &m, const Vec &axis, double degrees) {
    const auto [s, c] = trig(positive_mod(degrees, 360.0) * (std::numbers::pi / 180.0));
    // Match rotate()'s operation order, including the axis-aligned column.
    const Matrix base = m;
    for (size_t i = 0; i < 3; ++i) {
        const auto &v = identity[i];
        const Vec column = add(add(mul(v, c), mul(cross(axis, v), s)),
                               mul(axis, dot(axis, v) * (1.0 - c)));
        m[i] = linear(base, column);
    }
}

py::tuple freeze(const Matrix &m) {
    py::tuple result(4);
    for (size_t i = 0; i < m.size(); ++i)
        result[i] = py::make_tuple(m[i][0], m[i][1], m[i][2]);
    return result;
}

}  // namespace

py::tuple transform_value(Context &ctx, py::object value) {
    if (PyList_Check(value.ptr()) || PyTuple_Check(value.ptr())) return freeze(affine(ctx, value));
    // Consume the shared parser lazily so a geometric error precedes any
    // syntax error later in the same list. Freeze a Python pose only once.
    Matrix m = identity;
    bool first = true;
    for (py::handle token : value) {
        auto [op, data] = token.cast<std::pair<std::string, py::object>>();
        if (op == "matrix3d") {
            const Matrix local = affine(ctx, data);
            m = first ? local : product(ctx, m, local);
        } else if (op == "translate") {
            m[3] = translated(ctx, m, data.cast<Vec>());
        } else if (op == "scale") {
            const Vec factors = data.cast<Vec>();
            for (size_t i = 0; i < 3; ++i) {
                if (!factors[i]) ctx.error("3D scale factors cannot be zero", "E_3D");
                m[i] = mul(m[i], factors[i]);
            }
            validate_linear(ctx, m);
        } else if (op == "rotateX" || op == "rotateY" || op == "rotateZ") {
            rotate(m, identity[op.back() - 'X'], data.cast<double>());
            validate_linear(ctx, m);
        } else {
            ctx.error("transform supports translate, scale, rotateX, rotateY, rotateZ and matrix3d", "E_3D");
        }
        first = false;
    }
    return freeze(m);
}

py::tuple compose(Context &ctx, py::tuple parent, py::tuple local) {
    return freeze(product(ctx, parent.cast<Matrix>(), local.cast<Matrix>()));
}

}  // namespace vela3d::core
