// Expressions are lowered once per reachable root. Branches never go backwards:
// loops, callback re-entry and function recursion are managed outside this stack.
#include "velavm/machine.hpp"
#include "velavm/stack.hpp"

#include <string>
#include <utility>
#include <vector>

namespace velavm {
namespace {

#define VM_OPS(X) \
    X(TICK) X(PUSH) X(STRING) X(LOAD) X(REF) X(KEY) X(READ) X(READ_KEEP) X(CALLEE) \
    X(UNARY) X(BINARY) X(TYPEOF_ID) X(BRANCH) X(JUMP) X(TEST) X(TEST_SET) \
    X(MARK) X(END_CHAIN) X(OPTIONAL) X(UPDATE) X(BIND) X(STORE) X(ARGS) X(RESERVE_ARG) X(ARG) \
    X(ARRAY) X(OBJECT) X(APPEND) X(FIELD) X(EXTEND) X(MERGE) X(TEXT) X(JOIN) \
    X(CLOSURE) X(CHECK_NEW) X(CONSTRUCT) X(CALL)

#define VM_ENUM(name) k##name,
enum class Op { VM_OPS(VM_ENUM) };
#undef VM_ENUM

Op opcode(const std::string& name) {
#define VM_ENTRY(x) {#x, Op::k##x},
    static const std::unordered_map<std::string, Op> names{VM_OPS(VM_ENTRY)};
#undef VM_ENTRY
    auto it = names.find(name);
    if (it == names.end()) throw py::value_error("invalid VELA opcode");
    return it->second;
}
#undef VM_OPS

struct Instruction {
    Op op;
    Py_ssize_t at;
    py::object arg;
    std::size_t target;
    std::string symbol;
};

struct Chain {
    std::size_t depth, end;
    bool callee;
};

struct Operands {
    std::vector<py::object> values;
    std::vector<Chain> chains;

    void push(py::object value) { values.push_back(std::move(value)); }
    const py::object& top(std::size_t offset = 0) const {
        if (offset >= values.size()) throw py::value_error("invalid VELA stack depth");
        return values[values.size() - 1 - offset];
    }
    py::object pop() {
        if (values.empty()) throw py::value_error("empty VELA stack");
        auto value = std::move(values.back());
        values.pop_back();
        return value;
    }
    Chain end_chain() {
        if (chains.empty()) throw py::value_error("invalid VELA chain");
        auto mark = chains.back();
        chains.pop_back();
        return mark;
    }
};

}  // namespace

struct Code {
    py::object root;
    std::vector<Instruction> program;

    Code(py::handle node, const py::object& rows)
        : root(py::reinterpret_borrow<py::object>(node)) {
        const auto n = py::len(rows);
        program.reserve(n);
        for (auto row : rows) {
            const auto fields = py::cast<py::tuple>(row);
            if (fields.size() != 4) throw py::value_error("invalid VELA instruction");
            Instruction inst{opcode(fields[0].cast<std::string>()),
                             fields[1].cast<Py_ssize_t>(), fields[2],
                             fields[3].cast<std::size_t>(), {}};
            if (inst.op == Op::kBINARY || inst.op == Op::kUNARY ||
                inst.op == Op::kTEST || inst.op == Op::kTEST_SET)
                inst.symbol = inst.arg.cast<std::string>();
            if (inst.op == Op::kBRANCH || inst.op == Op::kJUMP || inst.op == Op::kMARK ||
                inst.op == Op::kTEST || inst.op == Op::kTEST_SET) {
                if (inst.target <= program.size() || inst.target > n)
                    throw py::value_error("invalid VELA branch target");
            }
            program.push_back(std::move(inst));
        }
    }
};

const Code& Machine::code(py::handle node) {
    auto& entry = expressions[node.ptr()];
    if (!entry) entry = std::make_shared<Code>(node, lower(node));
    return *entry;
}

py::object Machine::eval(py::handle node, py::handle env, py::handle sink) {
    check_stack();
    const auto& instructions = code(node).program;
    Operands stack;
    stack.values.reserve(8);
    std::size_t pc = 0;
    while (pc < instructions.size()) {
        const auto& [op, at, arg, target, symbol] = instructions[pc++];
        switch (op) {
        case Op::kTICK:
            charge(at);
            break;
        case Op::kPUSH:
            stack.push(arg);
            break;
        case Op::kSTRING:
            stack.push(vm.attr("string")(arg, at));
            break;
        case Op::kLOAD:
            stack.push(read(resolve(env, arg, at), py::none(), at, false));
            break;
        case Op::kREF:
            stack.push(resolve(env, arg, at));
            stack.push(py::none());
            break;
        case Op::kKEY:
            stack.push(vm.attr("property_key")(stack.pop(), at));
            break;
        case Op::kREAD:
        case Op::kREAD_KEEP:
        case Op::kCALLEE: {
            // A reference is a pair (receiver or cell, key or None). Compound
            // assignments retain both until the RHS has completed.
            auto value = read(stack.top(1), stack.top(), at,
                              op == Op::kCALLEE && arg.ptr() == Py_True && !sink.is_none());
            if (op != Op::kREAD_KEEP) stack.pop();
            if (op == Op::kREAD) stack.pop();
            stack.push(std::move(value));
            break;
        }
        case Op::kTYPEOF_ID: {
            auto cell = resolve(env, arg, at, true);
            stack.push(cell.is_none() ? py::str("undefined")
                                      : vm.attr("type_of")(read(cell, py::none(), at, false)));
            break;
        }
        case Op::kUNARY:
            stack.push(unary(symbol, stack.pop(), at));
            break;
        case Op::kBINARY: {
            auto right = stack.pop();
            stack.push(binary(symbol, stack.pop(), right, at));
            break;
        }
        case Op::kBRANCH:
            if (!truth(stack.pop())) pc = target;
            break;
        case Op::kJUMP:
            pc = target;
            break;
        case Op::kTEST:
        case Op::kTEST_SET: {
            auto left = stack.pop();
            const bool evaluate = symbol == "??" ? (left.is_none() || left.is(undefined))
                                                 : (truth(left) == (symbol == "&&"));
            if (!evaluate) {
                if (op == Op::kTEST_SET) {
                    stack.pop();
                    stack.pop();
                }
                stack.push(std::move(left));
                pc = target;
            }
            break;
        }
        case Op::kMARK:
            stack.chains.push_back({stack.values.size(), target, arg.ptr() == Py_True});
            break;
        case Op::kEND_CHAIN:
            stack.end_chain();
            break;
        case Op::kOPTIONAL:
            if (stack.top().is_none() || stack.top().is(undefined)) {
                auto mark = stack.end_chain();
                if (mark.depth > stack.values.size() || mark.end < pc)
                    throw py::value_error("invalid VELA optional chain");
                stack.values.resize(mark.depth);
                if (mark.callee) stack.push(py::none());
                stack.push(undefined);
                pc = mark.end;
            }
            break;
        case Op::kUPDATE: {
            auto key = stack.pop();
            auto obj = stack.pop();
            auto old = unary("+", read(obj, key, at, false), at);
            const double step = py::object(arg[py::int_(0)]).equal(py::str("++")) ? 1.0 : -1.0;
            auto value = write(obj, key, py::float_(old.cast<double>() + step), at);
            stack.push(arg[py::int_(1)].ptr() == Py_True ? value : old);
            break;
        }
        case Op::kBIND:
            vm.attr("bind")(arg, stack.top(), env, true);
            break;
        case Op::kSTORE: {
            auto value = stack.pop();
            auto key = stack.pop();
            stack.push(write(stack.pop(), key, value, at));
            break;
        }
        case Op::kARGS:
            stack.push(py::list());
            break;
        case Op::kARRAY:
        case Op::kOBJECT:
            charge(at, 1, 80);
            if (op == Op::kARRAY) stack.push(py::list());
            else stack.push(py::dict());
            break;
        case Op::kRESERVE_ARG:
            vm.attr("capacity")(py::len(stack.top()) + 1, at);
            break;
        case Op::kARG:
        case Op::kAPPEND: {
            auto value = stack.pop();
            auto& out = stack.top();
            if (op == Op::kAPPEND) vm.attr("capacity")(py::len(out) + 1, at);
            if (PyList_Append(out.ptr(), value.ptr()) < 0) throw py::error_already_set();
            break;
        }
        case Op::kFIELD: {
            auto value = stack.pop();
            auto key = stack.pop();
            auto& out = stack.top();
            vm.attr("capacity")(py::len(out) + !out.contains(key), at);
            out[key] = value;
            break;
        }
        case Op::kEXTEND:
        case Op::kMERGE: {
            auto value = stack.pop();
            vm.attr(op == Op::kEXTEND ? "extend_sequence" : "spread_object")(stack.top(), value, at);
            break;
        }
        case Op::kTEXT:
            stack.push(vm.attr("text")(stack.pop(), at));
            break;
        case Op::kJOIN:
            stack.push(vm.attr("join")(stack.pop(), "", at));
            break;
        case Op::kCLOSURE: {
            charge(at, 1, 128);
            const auto args = arg.cast<py::tuple>();
            const bool named = py::len(args[0]) > 0;
            auto capture = named ? env_type(env) : py::reinterpret_borrow<py::object>(env);
            auto fn = closure_type(args[0], args[1], args[2], capture);
            if (named) capture[args[0]] = cell_type(fn);
            stack.push(std::move(fn));
            break;
        }
        case Op::kCHECK_NEW: {
            py::object ctor = resolve(env, arg, at).attr("value");
            if (!ctor.is(globals[arg]))
                fail(at, "new supports only built-in constructors", "E_UNSUPPORTED");
            break;
        }
        case Op::kCONSTRUCT:
            stack.push(vm.attr("construct")(arg, stack.pop(), at));
            break;
        case Op::kCALL: {
            auto params = stack.pop();
            auto fn = stack.pop();
            auto receiver = stack.pop();
            // None retires only this closure. Another closure at the same call
            // site (even with the same body) may still be eligible.
            if (!numeric_call.is_none() &&
                Py_TYPE(fn.ptr()) == reinterpret_cast<PyTypeObject*>(closure_type.ptr()) &&
                !py::getattr(fn, numeric_key, unset).is_none()) {
                auto result = numeric_call(vm, fn, params, at);
                if (!result.is_none()) {
                    stack.push(std::move(result));
                    break;
                }
            }
            stack.push(call(fn, params, at, receiver, arg.ptr() == Py_True ? sink : py::none()));
            break;
        }
        }
    }
    if (stack.values.size() != 1 || !stack.chains.empty())
        throw py::value_error("invalid VELA expression result");
    return stack.pop();
}
}  // namespace velavm
