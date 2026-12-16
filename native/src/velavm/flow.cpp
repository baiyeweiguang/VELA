// A heap stack keeps nested XML elements and control blocks off the native
// call stack. A function or macro invocation starts a separate execution.
#include "velavm/machine.hpp"
#include "velavm/stack.hpp"

#include <memory>
#include <string>
#include <utility>
#include <variant>
#include <vector>

namespace velavm {
namespace {

enum class Op { function, declaration, seed, macro, expression, jump, ret, block,
                branch, selection, loop, emit, unknown };

Op opcode(const std::string& kind) {
    if (kind == "function") return Op::function;
    if (kind == "let" || kind == "const") return Op::declaration;
    if (kind == "seed") return Op::seed;
    if (kind == "macro") return Op::macro;
    if (kind == "expr") return Op::expression;
    if (kind == "return") return Op::ret;
    if (kind == "break" || kind == "continue") return Op::jump;
    if (kind == "block") return Op::block;
    if (kind == "if") return Op::branch;
    if (kind == "switch") return Op::selection;
    if (kind == "loop") return Op::loop;
    if (kind == "element" || kind == "literal" || kind == "space" || kind == "setting")
        return Op::emit;
    return Op::unknown;
}

struct Statement {
    py::object node, kind;
    py::tuple args;
    Py_ssize_t at;
    Op op;

    explicit Statement(py::handle stmt)
        : node(py::reinterpret_borrow<py::object>(stmt)), kind(stmt.attr("kind")),
          args(stmt.attr("args")), at(stmt.attr("at").cast<Py_ssize_t>()),
          op(opcode(kind.cast<std::string>())) {}
};

}  // namespace

// Keep the AST alive for the lifetime of the machine's identity cache. Only
// decode this block, never its nested blocks, including on unreachable paths.
struct BlockCode {
    py::object source;
    std::vector<Statement> instructions;

    explicit BlockCode(py::handle block) : source(py::reinterpret_borrow<py::object>(block)) {
        const auto code = block.attr("code");
        instructions.reserve(py::len(code));
        for (auto stmt : code) instructions.emplace_back(stmt);
    }
};

namespace {

struct Body {
    const BlockCode* code;
    py::object env, sink;
    const Statement* owner;
    std::size_t pc;
};

struct Loop {
    const Statement& stmt;
    py::object parent, sink, env;
    std::string kind;
    py::tuple names;
    py::object iterator, batch, iteration;
    std::size_t index = 0;
    bool writable = false;
    bool per_iteration = false;
};

// An emitter is the Python generator suspended at a child block.
using Frame = std::variant<Body, Loop, py::object>;

py::object next_value(py::handle iterator) {
    if (!PyIter_Check(iterator.ptr())) throw py::type_error("expected an iterator");
    auto value = py::reinterpret_steal<py::object>(PyIter_Next(iterator.ptr()));
    if (!value && PyErr_Occurred()) throw py::error_already_set();
    return value;
}

struct Flow {
    Machine& m;
    bool function;
    std::vector<Frame> stack;
    py::object result;
    py::object pending; // Jump or Python exception, propagated across suspended emitters.

    Flow(Machine& machine, bool is_function) : m(machine), function(is_function) {}

    void push(py::handle block, py::handle parent, py::handle sink,
              const Statement* owner = nullptr) {
        auto& code = m.blocks[block.ptr()];
        if (!code) code = std::make_shared<BlockCode>(block);
        auto env = m.vm.attr("scope")(block, parent);
        stack.emplace_back(Body{code.get(), std::move(env),
                                py::reinterpret_borrow<py::object>(sink), owner, 0});
    }

    void computed(const Statement& stmt, py::handle sink) {
        if (!sink.is_none() && sink.attr("visible").cast<bool>())
            m.vm.attr("event")("computed", stmt.kind, stmt.at);
    }

    void reset(const py::tuple& args, py::handle env) {
        if (args.empty()) {
            m.vm.attr("reset_random")(py::none());
            return;
        }
        const auto at = args[0].attr("at").cast<Py_ssize_t>();
        auto value = m.eval(args[0], env);
        if (!PyFloat_Check(value.ptr()) || !value.attr("is_integer")().cast<bool>())
            m.fail(at, "!seed requires a finite integer", "E_TYPE");
        py::object seed;
        try {
            seed = m.validate_seed(py::int_(value));
        } catch (const py::error_already_set& error) {
            if (!error.matches(PyExc_ValueError)) throw;
            m.fail(at, py::str(error.value()).cast<std::string>().c_str(), "E_TYPE");
        }
        m.vm.attr("reset_random")(seed);
    }

    void select(const Statement& stmt, py::handle env, py::handle sink) {
        auto value = m.eval(stmt.args[0], env);
        push(stmt.args[2], env, sink, &stmt);
        auto& body = std::get<Body>(stack.back());
        body.pc = body.code->instructions.size();
        for (auto item : stmt.args[1]) {
            auto entry = item.cast<py::tuple>();
            bool fallback = entry[0].is_none();
            if (fallback || m.equal(value, m.eval(entry[0], body.env))) {
                body.pc = entry[1].cast<std::size_t>();
                if (!fallback) break;
            }
        }
    }

    // An element emits its header, yields the child block, then closes on
    // resumption. Throwing failures back preserves the XML origin and finally
    // clauses even when a break/return crosses many open elements.
    void resume(py::object generator) {
        py::object request;
        if (pending) {
            try {
                request = generator.attr("throw")(std::exchange(pending, py::object{}));
            } catch (const py::error_already_set& error) {
                if (error.matches(PyExc_StopIteration)) return;
                throw;
            }
        } else {
            request = next_value(generator);
            if (!request) return;
        }
        auto child = request.cast<py::tuple>();
        stack.emplace_back(std::move(generator));
        push(child[0], child[1], child[2]);
    }

    void step(const Statement& stmt, py::handle env, py::handle sink) {
        m.charge(stmt.at);
        const auto& a = stmt.args;
        switch (stmt.op) {
            case Op::function:
                return; // Hoisted during scope creation.
            case Op::declaration:
                if (a.size() > 1) m.charge(stmt.at, a.size() - 1);
                for (auto item : a) {
                    auto pair = item.cast<py::tuple>();
                    auto value = pair[1].is_none() ? m.undefined : m.eval(pair[1], env);
                    m.vm.attr("bind")(pair[0], value, env);
                }
                break;
            case Op::seed:
                reset(a, env);
                break;
            case Op::macro:
                env[a[0]].attr("value") = m.closure_type(a[0], a[1], a[2], env, true,
                                                         sink.attr("lexical"));
                break;
            case Op::expression:
                m.eval(a[0], env, sink);
                break;
            case Op::ret:
                // A function has no emitters or iteration batches to unwind.
                // A macro must finalize both before propagating its return.
                if (function) {
                    result = a.empty() ? m.undefined : m.eval(a[0], env);
                    return;
                }
                [[fallthrough]];
            case Op::jump:
                pending = m.jump_type(stmt.kind, a.empty() ? m.undefined : m.eval(a[0], env));
                return;
            case Op::block:
                push(a[0], env, sink, &stmt);
                return;
            case Op::branch: {
                auto branch = a[m.truth(m.eval(a[0], env)) ? 1 : 2];
                if (branch.is_none()) break;
                push(branch, env, sink, &stmt);
                return;
            }
            case Op::selection:
                select(stmt, env, sink);
                return;
            case Op::loop:
                start(stmt, env, sink);
                return;
            case Op::emit:
                resume(m.vm.attr("emit")(stmt.node, env, sink));
                return;
            case Op::unknown:
                m.fail(stmt.at, "Cannot execute statement", "E_UNSUPPORTED");
        }
        computed(stmt, sink);
    }

    void cells(Loop& loop) {
        for (auto name : loop.names) loop.env[name] = m.cell_type(m.unset, loop.writable);
    }

    void start(const Statement& stmt, py::handle parent, py::handle sink) {
        const auto& a = stmt.args;
        Loop loop{stmt, py::reinterpret_borrow<py::object>(parent),
                  py::reinterpret_borrow<py::object>(sink), m.env_type(parent),
                  a[0].cast<std::string>(), py::tuple(), {}, {}, {}};
        if (!a[1].is_none()) {
            const Statement init(a[1]);
            if (init.op == Op::declaration) {
                loop.names = py::tuple(m.binding_names(init.node));
                loop.writable = init.kind.cast<std::string>() == "let";
                cells(loop);
            } else if (init.op != Op::expression) {
                m.fail(init.at, "Invalid loop initializer", "E_UNSUPPORTED");
            }
            if (loop.kind != "of") step(init, loop.env, sink);
        }
        loop.per_iteration = !loop.names.empty() && loop.kind == "for" && loop.writable;
        if (loop.per_iteration)
            loop.env = m.vm.attr("next_iteration")(loop.env, loop.names, stmt.at);
        if (loop.kind == "of")
            loop.iterator = m.vm.attr("iterable")(m.eval(a[2], loop.env), stmt.at);
        if (!sink.is_none())
            loop.iteration = py::getattr(sink, "iteration", py::none());
        begin(std::move(loop));
    }

    void begin(Loop loop) {
        const auto& a = loop.stmt.args;
        const auto at = loop.stmt.at;
        m.charge(at);
        if (loop.iterator) {
            auto value = next_value(loop.iterator);
            if (!value || value.is(m.unset)) {
                computed(loop.stmt, loop.sink);
                return;
            }
            loop.env = m.env_type(loop.parent);
            m.charge(at, 1, 96 + 80 * loop.names.size());
            cells(loop);
            auto decl = a[1].attr("args").cast<py::tuple>();
            m.vm.attr("bind")(decl[0].cast<py::tuple>()[0], value, loop.env);
        } else if (loop.kind != "do" && !a[2].is_none() && !m.truth(m.eval(a[2], loop.env))) {
            computed(loop.stmt, loop.sink);
            return;
        }
        if (loop.sink.is_none()) {
            loop.batch = py::none();
        } else if (loop.iteration.is_none()) {
            // Older Python packages expose only the generic batch factory.
            loop.batch = loop.sink.attr("batch")();
        } else {
            loop.batch = loop.iteration(at, loop.index++, loop.env, loop.names);
        }
        stack.emplace_back(std::move(loop));
        auto& active = std::get<Loop>(stack.back());
        push(a[4], active.env, active.batch);
    }

    void advance(Loop loop) {
        const auto& a = loop.stmt.args;
        const auto at = loop.stmt.at;
        bool stop = false;
        if (pending) {
            if (!py::isinstance(pending, m.jump_type)) return;
            const auto kind = pending.attr("kind").cast<std::string>();
            stop = kind != "continue";
            if (kind != "return") pending = {};
        }
        if (!stop) {
            if (loop.per_iteration)
                loop.env = m.vm.attr("next_iteration")(loop.env, loop.names, at);
            if (!a[3].is_none())
                for (auto update : a[3]) m.eval(update, loop.env);
            if (loop.kind == "do") stop = !m.truth(m.eval(a[2], loop.env));
        }
        if (!loop.batch.is_none()) m.vm.attr("commit")(loop.sink, loop.batch, "iteration", at);
        if (pending) return;
        if (stop) computed(loop.stmt, loop.sink);
        else begin(std::move(loop));
    }

    void tick() {
        if (auto* body = std::get_if<Body>(&stack.back())) {
            if (!pending && body->pc < body->code->instructions.size()) {
                // step can push more frames. The instruction belongs to the
                // machine's cache, and both borrowed handles are passed by value.
                step(body->code->instructions[body->pc++], body->env, body->sink);
                return;
            }
            if (pending && py::isinstance(pending, m.error_type)) {
                m.vm.attr("capture")(pending, body->env);
            }
            const auto* owner = body->owner;
            auto sink = std::move(body->sink);
            stack.pop_back();
            if (!owner) return;
            if (owner->op == Op::selection && pending && py::isinstance(pending, m.jump_type)
                && pending.attr("kind").cast<std::string>() == "break") pending = {};
            if (!pending) computed(*owner, sink);
        } else if (auto* loop = std::get_if<Loop>(&stack.back())) {
            auto current = std::move(*loop);
            stack.pop_back();
            advance(std::move(current));
        } else {
            auto emitter = std::move(std::get<py::object>(stack.back()));
            stack.pop_back();
            resume(std::move(emitter));
        }
    }

    py::object run(py::handle block, py::handle parent, py::handle sink) {
        push(block, parent, sink);
        while (!result && !stack.empty()) {
            try {
                tick();
            } catch (const py::error_already_set& error) {
                pending = error.value();
                if (error.trace() && PyException_SetTraceback(pending.ptr(), error.trace().ptr()) < 0)
                    throw py::error_already_set();
            }
        }
        if (pending) {
            PyErr_SetObject(reinterpret_cast<PyObject*>(Py_TYPE(pending.ptr())), pending.ptr());
            throw py::error_already_set();
        }
        return result ? result : m.undefined;
    }
};
}  // namespace

void Machine::execute(py::handle block, py::handle parent, py::handle sink) {
    check_stack();
    Flow(*this, false).run(block, parent, sink);
}

py::object Machine::function_body(py::handle block, py::handle parent) {
    check_stack();
    return Flow(*this, true).run(block, parent, py::none());
}

}  // namespace velavm
