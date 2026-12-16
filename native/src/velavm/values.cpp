#include "velavm/machine.hpp"

#include <cmath>
#include <cstdint>
#include <limits>
#include <optional>
#include <string_view>

namespace velavm {
namespace {
constexpr double nan_value = std::numeric_limits<double>::quiet_NaN();
constexpr double infinity = std::numeric_limits<double>::infinity();

// Only these conversions are independent of the execution budget. Strings and
// containers must follow the same conversion and charging order as Runtime.
std::optional<double> scalar(py::handle value, py::handle undefined) {
    if (PyFloat_Check(value.ptr())) return PyFloat_AS_DOUBLE(value.ptr());
    if (value.ptr() == Py_True) return 1.0;
    if (value.ptr() == Py_False || value.is_none()) return 0.0;
    if (value.is(undefined)) return nan_value;
    return std::nullopt;
}

// ECMAScript ToUint32 truncates first and wraps modulo 2^32. Avoid an
// out-of-range float-to-integer conversion even for DBL_MAX and infinities.
std::uint32_t uint32(double x) {
    if (!std::isfinite(x)) return 0;
    if (std::abs(x) >= 0x1p63) x = std::fmod(x, 0x1p32);
    return static_cast<std::uint32_t>(static_cast<std::int64_t>(x));
}

double divide(double x, double y) {
    if (y != 0.0) return x / y;
    if (x == 0.0 || std::isnan(x)) return nan_value;
    return std::signbit(x) != std::signbit(y) ? -infinity : infinity;
}
}  // namespace

bool Machine::truth(py::handle value) {
    if (PyFloat_Check(value.ptr())) {
        const double x = PyFloat_AS_DOUBLE(value.ptr());
        return x != 0.0 && !std::isnan(x);
    }
    if (PyUnicode_Check(value.ptr())) return PyUnicode_GET_LENGTH(value.ptr()) != 0;
    // Arrays and objects are truthy even when empty.
    return !value.is_none() && !value.is(undefined) && value.ptr() != Py_False;
}

bool Machine::equal(py::handle x, py::handle y) {
    if (Py_TYPE(x.ptr()) != Py_TYPE(y.ptr())) return false;
    // Do not short-circuit on identity for NaN.
    if (PyFloat_Check(x.ptr())) return PyFloat_AS_DOUBLE(x.ptr()) == PyFloat_AS_DOUBLE(y.ptr());
    if (PyUnicode_Check(x.ptr())) {
        const int result = PyObject_RichCompareBool(x.ptr(), y.ptr(), Py_EQ);
        if (result < 0) throw py::error_already_set();
        return result != 0;
    }
    return x.is(y);
}

py::object Machine::unary(std::string_view op, py::handle value, Py_ssize_t at) {
    if (op == "!") return py::bool_(!truth(value));
    if (op == "typeof") return vm.attr("type_of")(value);
    const auto n = scalar(value, undefined);
    const double x = n ? *n : vm.attr("numeric")(value, at).cast<double>();
    if (op == "~") return py::float_(static_cast<double>(~static_cast<std::int32_t>(uint32(x))));
    return py::float_(op == "-" ? -x : x);
}

py::object Machine::binary(std::string_view op, py::handle x, py::handle y, Py_ssize_t at) {
    if (op == "===") return py::bool_(equal(x, y));
    if (op == "!==") return py::bool_(!equal(x, y));
    const auto lhs = scalar(x, undefined), rhs = scalar(y, undefined);
    if (!lhs || !rhs || op == "**") return vm.attr("binary")(py::str(op), x, y, at);
    const double a = *lhs, b = *rhs;

    if (op == "+") return py::float_(a + b);
    if (op == "-") return py::float_(a - b);
    if (op == "*") return py::float_(a * b);
    if (op == "/") return py::float_(divide(a, b));
    if (op == "%") {
        return py::float_(b == 0.0 || std::isinf(a) ? nan_value : std::fmod(a, b));
    }
    if (op == "<") return py::bool_(a < b);
    if (op == ">") return py::bool_(a > b);
    if (op == "<=") return py::bool_(a <= b);
    if (op == ">=") return py::bool_(a >= b);

    const auto left = uint32(a), right = uint32(b);
    const auto shift = right & 31u;
    if (op == ">>>") return py::float_(static_cast<double>(left >> shift));
    if (op == ">>") {
        return py::float_(static_cast<double>(static_cast<std::int32_t>(left) >> shift));
    }
    // C++20 specifies arithmetic signed right shift. Left shift in unsigned
    // space so the low 32 bits are retained for negative inputs as well.
    std::uint32_t bits;
    if (op == "&") bits = left & right;
    else if (op == "|") bits = left | right;
    else if (op == "^") bits = left ^ right;
    else if (op == "<<") bits = left << shift;
    else fail(at, "Unknown binary operator", "E_UNSUPPORTED");
    return py::float_(static_cast<double>(static_cast<std::int32_t>(bits)));
}
}  // namespace velavm
