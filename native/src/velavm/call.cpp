#include "velavm/machine.hpp"
#include "velavm/stack.hpp"
#include "vela3d/core/geometry.hpp"
#include "vela3d/extend/vectors.hpp"

#include <cmath>
#include <utility>
#include <vector>

namespace velavm {

// Closures created in separate iterations share syntax but not captured cells.
// Cache only the binding plan, retaining its source list as the identity key.
struct ParamCode {
    struct Parameter {
        py::object target;
        Py_ssize_t at;
        bool rest;
        std::vector<py::object> names;
    };
    py::object source;
    std::vector<Parameter> items;
    bool plain = true;

    ParamCode(py::object params, py::handle binding_names) : source(std::move(params)) {
        for (auto param : source) {
            py::object kind = param.attr("kind");
            const bool rest = kind.equal(py::str("rest"));
            plain &= kind.equal(py::str("id"));
            auto target = py::reinterpret_borrow<py::object>(param);
            if (rest) target = param.attr("args")[py::int_(0)];
            Parameter entry{std::move(target), param.attr("at").cast<Py_ssize_t>(), rest, {}};
            for (auto name : binding_names(param)) {
                entry.names.push_back(py::reinterpret_borrow<py::object>(name));
            }
            items.push_back(std::move(entry));
        }
    }
};

namespace {
// Mixed callbacks (paint strings, control flow) cannot be specialized as a
// whole. Inline the pure vector calls individually after ordinary stack and
// depth checks. Decline *before* charging on any nonstandard input so that
// the model adapter still owns the precise validation diagnostic.
bool point(py::handle value, vela3d::core::Vec& v) {
    if (!PyList_CheckExact(value.ptr()) || PyList_GET_SIZE(value.ptr()) != 3) return false;
    for (int i = 0; i < 3; ++i) {
        auto x = PyList_GET_ITEM(value.ptr(), i);
        if (!PyFloat_CheckExact(x) || !(std::abs(PyFloat_AS_DOUBLE(x)) <= 1e24)) return false;
        v[i] = PyFloat_AS_DOUBLE(x);
    }
    return true;
}

py::object vector_call(Machine& m, py::handle name, py::handle args, Py_ssize_t at) {
    auto op = name.cast<std::string_view>();
    if (!op.starts_with("std:3d.") || !PyList_CheckExact(args.ptr())) return {};
    op.remove_prefix(7);
    if (op != "dot" && op != "cross" && op != "normalize") return {};
    const bool unit = op == "normalize";
    vela3d::core::Vec a{}, b{};
    if (PyList_GET_SIZE(args.ptr()) != (unit ? 1 : 2) ||
        !point(PyList_GET_ITEM(args.ptr(), 0), a) ||
        (!unit && !point(PyList_GET_ITEM(args.ptr(), 1), b))) return {};
    const auto normal = unit ? vela3d::core::normalized(a) : std::nullopt;
    if (unit && !normal) return {};
    vela3d::extend::vector_cost(op, [&](auto n) { m.charge(at, n, 32 * n); },
                               [&](auto work, auto size) { m.charge(at, work, size); });
    if (op == "dot") return py::float_(vela3d::core::dot(a, b));
    const auto v = unit ? *normal : vela3d::core::cross(a, b);
    py::list result(3);
    for (int i = 0; i < 3; ++i) result[i] = py::float_(v[i]);
    return result;
}

struct Frame {
    py::list stack;
    Py_ssize_t depth;

    ~Frame() {
        // Drop the name/offset pair even if cancellation raised a non-VELA exception.
        if (PyList_SetSlice(stack.ptr(), depth, depth + 1, nullptr) < 0) PyErr_Clear();
    }
};

py::object bind_parameters(Machine& m, py::handle fn, py::handle args, Py_ssize_t at) {
    auto local = m.env_type(fn.attr("env"));
    m.charge(at, 1, 128);
    py::object params = fn.attr("params");
    auto& plan = m.parameters[params.ptr()];
    if (!plan) plan = std::make_shared<ParamCode>(params, m.binding_names);
    const auto n = py::len(args);
    // Defaults and destructuring can inspect other bindings. Initialize all
    // cells to UNSET first unless every parameter is a plain identifier.
    std::size_t i = 0;
    for (const auto& param : plan->items) {
        for (const auto& name : param.names) {
            m.charge(param.at, 1, 80);
            py::object value = m.unset;
            if (plan->plain) value = i < n ? args[py::int_(i)].cast<py::object>() : m.undefined;
            local[name] = m.cell_type(value, true);
        }
        ++i;
    }
    if (!plan->plain) {
        i = 0;
        for (const auto& param : plan->items) {
            py::object value;
            if (param.rest) {
                const auto count = i < n ? n - i : 0;
                m.vm.attr("capacity")(count, param.at, count);
                value = args[py::slice(i, n, 1)];
            } else {
                value = i < n ? args[py::int_(i)].cast<py::object>() : m.undefined;
            }
            m.vm.attr("bind")(param.target, value, local);
            ++i;
        }
    }
    return local;
}
}  // namespace

py::object Machine::call(py::handle fn, py::handle args, Py_ssize_t at, py::handle receiver,
                         py::handle sink) {
    charge(at, 1, 64);
    const bool native = py::isinstance(fn, native_type);
    if (!native && !py::isinstance(fn, closure_type)) fail(at, "Call target is not a function", "E_TYPE");

    py::list stack = vm.attr("stack");
    const auto depth = PyList_Size(stack.ptr());
    if (py::int_(depth) >= py::object(vm.attr("limits").attr("depth"))) {
        auto exc = vm.attr("exceeded")(at, "depth", depth + 1);
        PyErr_SetObject(error_type.ptr(), exc.ptr());
        throw py::error_already_set();
    }
    check_stack();
    py::object name = fn.attr("name");
    stack.append(py::make_tuple(py::len(name) ? name : py::str("<lambda>"), at));
    Frame frame{std::move(stack), depth};
    try {
        if (native) {
            if (fast_vectors && PyUnicode_Check(name.ptr()) && PyUnicode_GET_LENGTH(name.ptr()) >= 10) {
                if (auto value = vector_call(*this, name, args, at)) {
                    model_counts["model_calls"] = model_counts.attr("get")("model_calls", 0) + py::int_(1);
                    numeric_counts["vector_calls"] = py::object(numeric_counts["vector_calls"]) + py::int_(1);
                    return value;
                }
            }
            return vm.attr("native")(name, args, receiver, at);
        }

        auto local = bind_parameters(*this, fn, args, at);
        if (fn.attr("macro").cast<bool>()) {
            if (sink.is_none()) fail(at, "Macros can only be called inside visual blocks", "E_MACRO_CONTEXT");
            vm.attr("expand")(fn, local, sink, at);
            return undefined;
        }
        py::object body = fn.attr("body");
        if (py::isinstance(body, expr_type)) {
            try {
                return eval(body, local);
            } catch (py::error_already_set& exc) {
                if (exc.matches(error_type)) vm.attr("capture")(exc.value(), local);
                throw;
            }
        }
        try {
            return function_body(body, local);
        } catch (py::error_already_set& exc) {
            if (!exc.matches(jump_type)) throw;
            if (!py::object(exc.value().attr("kind")).equal(py::str("return"))) {
                fail(at, "Control flow cannot cross a function boundary", "E_CONTROL_FLOW");
            }
            return exc.value().attr("value");
        }
    } catch (py::error_already_set& exc) {
        if (exc.matches(error_type) && !py::len(exc.value().attr("stack"))) {
            exc.value().attr("stack") = py::tuple(frame.stack);
        }
        throw;
    }
}
}  // namespace velavm
