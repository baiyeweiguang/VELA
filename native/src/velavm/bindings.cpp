#include "common/sincos.hpp"
#include "velavm/machine.hpp"

PYBIND11_MODULE(_vela_nativevm, m) {
    namespace py = pybind11;
    using velavm::Machine;
    m.def("sincos", [](double angle) {
        const auto [s, c] = vela::common::sincos_pair(angle);
        return py::make_tuple(s, c);
    });
    m.attr("API_VERSION") = 2;
    m.attr("NUMERIC_CALL") = true;
    m.attr("LOOP_CONTEXT") = true;
    m.attr("__version__") = VELA_NATIVE_VERSION;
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
