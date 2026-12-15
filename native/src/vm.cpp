// CPython owns the values and built-in library. The VM holds the GIL and
// shares the compiler's counters, even when a callback re-enters the machine.
#include "velavm/machine.hpp"

#include <limits>

namespace velavm {
py::tuple sincos(double angle);
namespace {
constexpr auto max_count = std::numeric_limits<std::uint64_t>::max();

bool count(py::handle x, std::uint64_t& out) {
    if (!x || !PyLong_CheckExact(x.ptr())) return false;
    out = PyLong_AsUnsignedLongLong(x.ptr());
    if (out != max_count || !PyErr_Occurred()) return true;
    PyErr_Clear();
    return false;
}

py::object attribute(py::handle obj, py::handle key) {
    PyObject* result = PyObject_GetAttr(obj.ptr(), key.ptr());
    if (!result) throw py::error_already_set();
    return py::reinterpret_steal<py::object>(result);
}
}  // namespace

Machine::Machine(py::object compiler) : vm(std::move(compiler)) {
    auto runtime = py::module_::import("vela.runtime");
    undefined = runtime.attr("UNDEFINED");
    unset = runtime.attr("UNSET");
    jump_type = runtime.attr("Jump");
    error_type = runtime.attr("VelaError");
    env_type = runtime.attr("Env");
    cell_type = runtime.attr("Cell");
    native_type = runtime.attr("Native");
    closure_type = runtime.attr("Closure");
    binding_names = runtime.attr("binding_names");
    validate_seed = runtime.attr("validate_seed");
    globals = runtime.attr("GLOBALS");
    expr_type = runtime.attr("Expr");
    lower = py::module_::import("vela.bytecode").attr("lower");
    numeric_call = py::getattr(vm, "numeric_call", py::none());
    numeric_key = py::str("_numeric");
    state = vm.attr("__dict__");
    steps_key = py::str("steps");
    allocation_key = py::str("allocated");
    parent_key = py::str("parent");
    value_key = py::str("value");
    writable_key = py::str("writable");
    auto limits = vm.attr("limits");
    fast_charge = PyDict_CheckExact(state.ptr()) && vm.attr("cancel").is_none()
        && vm.attr("on_step").is_none()
        && count(limits.attr("steps"), step_limit)
        && count(limits.attr("allocation"), allocation_limit);
    fast_vectors = fast_charge && !numeric_call.is_none()
                   && py::int_(3) <= py::object(limits.attr("array"));
    if (fast_vectors) {
        model_counts = vm.attr("backend3d").attr("counters");
        numeric_counts = vm.attr("numeric_stats");
    }
}

void Machine::fail(Py_ssize_t at, const char* message, const char* code) {
    auto exc = error_type(at, message, code);
    PyErr_SetObject(error_type.ptr(), exc.ptr());
    throw py::error_already_set();
}

void Machine::charge(Py_ssize_t at, std::uint64_t steps, std::uint64_t size) {
    // Keep counters visible to Python between instructions. With a cancellation
    // or step hook, honor changes to limits and cancellation during a callback.
    std::uint64_t before, allocated;
    if (!fast_charge ||
        !count(PyDict_GetItem(state.ptr(), steps_key.ptr()), before) ||
        !count(PyDict_GetItem(state.ptr(), allocation_key.ptr()), allocated) ||
        steps > max_count - before || size > max_count - allocated ||
        before + steps > step_limit || allocated + size > allocation_limit) {
        vm.attr("charge")(at, steps, size);
        return;
    }
    if (PyDict_SetItem(state.ptr(), steps_key.ptr(), py::int_(before + steps).ptr()) < 0 ||
        (size && PyDict_SetItem(state.ptr(), allocation_key.ptr(),
                                py::int_(allocated + size).ptr()) < 0)) {
        throw py::error_already_set();
    }
    if ((before >> 10) != ((before + steps) >> 10) && PyErr_CheckSignals() < 0)
        throw py::error_already_set();
}

py::object Machine::resolve(py::handle env, py::handle name, Py_ssize_t at, bool allow_missing) {
    auto current = py::reinterpret_borrow<py::object>(env);
    while (PyDict_Check(current.ptr())) {
        auto cell = PyDict_GetItemWithError(current.ptr(), name.ptr());
        if (cell) {
            auto result = py::reinterpret_borrow<py::object>(cell);
            if (!attribute(result, value_key).is(unset)) return result;
            break;  // use the reference diagnostic for the temporal dead zone
        }
        if (PyErr_Occurred()) throw py::error_already_set();
        current = attribute(current, parent_key);
    }
    return env.attr("resolve")(name, at, py::arg("allow_missing") = allow_missing);
}

py::object Machine::read(py::handle obj, py::handle key, Py_ssize_t at, bool allow_macro) {
    if (key.is_none()) {
        auto value = attribute(obj, value_key);
        if (!allow_macro && Py_TYPE(value.ptr()) == reinterpret_cast<PyTypeObject*>(closure_type.ptr())
            && value.attr("macro").ptr() == Py_True) {
            fail(at, "宏只能在视觉块中作为语句调用", "E_MACRO_CONTEXT");
        }
        return value;
    }
    if (PyDict_CheckExact(obj.ptr())) {
        auto item = PyDict_GetItemWithError(obj.ptr(), key.ptr());
        if (item) return py::reinterpret_borrow<py::object>(item);
        if (PyErr_Occurred()) throw py::error_already_set();
        return undefined;
    }
    return vm.attr("get")(py::make_tuple(obj, key), at, allow_macro);
}

py::object Machine::write(py::handle obj, py::handle key, py::handle value, Py_ssize_t at) {
    if (key.is_none() && attribute(obj, writable_key).ptr() == Py_True) {
        if (PyObject_SetAttr(obj.ptr(), value_key.ptr(), value.ptr()) < 0)
            throw py::error_already_set();
        return py::reinterpret_borrow<py::object>(value);
    }
    return vm.attr("put")(py::make_tuple(obj, key), value, at);
}
}  // namespace velavm

PYBIND11_MODULE(_vela_nativevm, m) {
    namespace py = pybind11;
    using velavm::Machine;
    m.def("sincos", &velavm::sincos);
    m.attr("API_VERSION") = 2;
    m.attr("NUMERIC_CALL") = true;
    m.attr("__version__") = VELA3D_VERSION;
    py::class_<Machine>(m, "Machine")
        .def(py::init<py::object>())
        .def("execute", &Machine::execute)
        .def("eval", &Machine::eval, py::arg("node"), py::arg("env"),
             py::arg("sink") = py::none())
        .def("call", &Machine::call, py::arg("fn"), py::arg("args"), py::arg("at"),
             py::arg("receiver") = py::none(), py::arg("sink") = py::none())
        .def_property_readonly("code_counts", [](const Machine& machine) {
            return py::make_tuple(machine.blocks.size(), machine.expressions.size());
        });
}
