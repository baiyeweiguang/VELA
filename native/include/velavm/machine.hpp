#pragma once

#include <pybind11/pybind11.h>

#include <cstdint>
#include <memory>
#include <string_view>
#include <unordered_map>

namespace velavm {
namespace py = pybind11;

struct BlockCode;
struct Code;
struct ParamCode;

class Machine {
public:
    explicit Machine(py::object compiler);

    py::object vm, undefined, unset, jump_type, error_type, env_type, cell_type,
        closure_type, native_type, binding_names, validate_seed, globals, expr_type;

    // Each entry owns its AST key for the lifetime of this compilation.
    std::unordered_map<PyObject*, std::shared_ptr<BlockCode>> blocks;
    std::unordered_map<PyObject*, std::shared_ptr<Code>> expressions;
    std::unordered_map<PyObject*, std::shared_ptr<ParamCode>> parameters;

    void execute(py::handle block, py::handle parent, py::handle sink);
    py::object function_body(py::handle block, py::handle parent);
    py::object eval(py::handle node, py::handle env, py::handle sink = py::none());
    py::object call(py::handle fn, py::handle args, Py_ssize_t at, py::handle receiver,
                    py::handle sink);
    py::object binary(std::string_view op, py::handle x, py::handle y, Py_ssize_t at);
    py::object unary(std::string_view op, py::handle value, Py_ssize_t at);
    bool truth(py::handle value);
    bool equal(py::handle x, py::handle y);
    void charge(Py_ssize_t at, std::uint64_t steps = 1, std::uint64_t size = 0);
    [[noreturn]] void fail(Py_ssize_t at, const char* message, const char* code);

private:
    py::object numeric_call, numeric_key, lower, state;
    py::object steps_key, allocation_key, parent_key, value_key, writable_key;
    std::uint64_t step_limit = 0, allocation_limit = 0;
    bool fast_charge = false, fast_vectors = false;
    py::object model_counts, numeric_counts;

    py::object resolve(py::handle env, py::handle name, Py_ssize_t at, bool allow_missing = false);
    py::object read(py::handle obj, py::handle key, Py_ssize_t at, bool allow_macro);
    py::object write(py::handle obj, py::handle key, py::handle value, Py_ssize_t at);
    const Code& code(py::handle node);
};
}  // namespace velavm
