#include "vela3d/model.hpp"
#include "vela3d/vectors.hpp"

#include <pybind11/stl.h>

#include <algorithm>
#include <cmath>
#include <tuple>
#include <vector>

namespace vela3d::model {
namespace {
using Index = std::size_t;
using Code = std::vector<std::tuple<Index, std::string, std::vector<Index>>>;
enum class Op { load, dot, cross, normalize, add, sub, mul, div, neg };
struct Instruction {
    Op op;
    Index dst;
    std::array<Index, 6> args{};
};

// A straight-line region of a metered numeric plan. Bind register indices
// once. Only values crossing its boundary are boxed; all intermediate arrays
// are represented by three binary64 registers. No user code runs here.
class VectorBlock {
    std::vector<Instruction> code;
    std::vector<Index> inputs, outputs;
    std::vector<double> reg;

    static double number(py::handle x) {
        if (!PyFloat_CheckExact(x.ptr())) throw py::value_error();
        return PyFloat_AS_DOUBLE(x.ptr());
    }

    Vec point(const Instruction& ins, Index offset) const {
        Vec v;
        for (Index i = 0; i < 3; ++i) {
            v[i] = reg[ins.args[offset + i]];
            if (!(std::abs(v[i]) <= 1e24)) throw py::value_error();
        }
        return v;
    }

public:
    VectorBlock(Index size, const Code& rows, const std::vector<Index>& live) {
        if (size > 4096 || rows.size() > 512) throw py::value_error();
        reg.resize(size);
        std::vector<bool> defined(size), loaded(size);
        for (const auto& [dst, name, args] : rows) {
            Op op;
            if (name == "load3") op = Op::load;
            else if (name == "dot") op = Op::dot;
            else if (name == "cross") op = Op::cross;
            else if (name == "normalize") op = Op::normalize;
            else if (name == "+") op = Op::add;
            else if (name == "-") op = Op::sub;
            else if (name == "*") op = Op::mul;
            else if (name == "/") op = Op::div;
            else if (name == "neg") op = Op::neg;
            else throw py::value_error();
            const Index n = op == Op::load || op == Op::neg ? 1 : op == Op::normalize ? 3 :
                            op == Op::dot || op == Op::cross ? 6 : 2;
            const Index width = op == Op::load || op == Op::normalize || op == Op::cross ? 3 : 1;
            if (args.size() != n || dst >= size || width > size - dst) throw py::value_error();
            Instruction ins{op, dst};
            for (Index i = 0; i < n; ++i) {
                const auto slot = args[i];
                if (slot >= size) throw py::value_error();
                if (op != Op::load && !defined[slot] && !loaded[slot]) {
                    inputs.push_back(slot);
                    loaded[slot] = true;
                }
                ins.args[i] = slot;
            }
            for (Index i = 0; i < width; ++i) defined[dst + i] = true;
            code.push_back(ins);
        }
        for (auto i : live) {
            if (i >= size) throw py::value_error();
            if (defined[i]) outputs.push_back(i);
        }
    }

    void run(py::list values) {
        if (values.size() != reg.size()) throw py::value_error();
        for (auto i : inputs) reg[i] = number(values[i]);
        for (const auto& ins : code) {
            auto dst = &reg[ins.dst];
            const auto& a = ins.args;
            switch (ins.op) {
            case Op::load: {
                auto row = PyList_GET_ITEM(values.ptr(), a[0]);
                if (!PyList_CheckExact(row) || PyList_GET_SIZE(row) != 3) throw py::value_error();
                for (int i = 0; i < 3; ++i) dst[i] = number(PyList_GET_ITEM(row, i));
                break;
            }
            case Op::normalize: {
                auto v = normalized(point(ins, 0));
                if (!v) throw py::value_error();
                std::copy(v->begin(), v->end(), dst);
                break;
            }
            case Op::cross: {
                const auto v = cross(point(ins, 0), point(ins, 3));
                std::copy(v.begin(), v.end(), dst);
                break;
            }
            case Op::dot: *dst = dot(point(ins, 0), point(ins, 3)); break;
            case Op::neg: *dst = -reg[a[0]]; break;
            case Op::add: *dst = reg[a[0]] + reg[a[1]]; break;
            case Op::sub: *dst = reg[a[0]] - reg[a[1]]; break;
            case Op::mul: *dst = reg[a[0]] * reg[a[1]]; break;
            case Op::div:
                if (!reg[a[1]]) throw py::value_error();
                *dst = reg[a[0]] / reg[a[1]];
                break;
            }
        }
        for (auto i : outputs) values[i] = py::float_(reg[i]);
    }
};
} // namespace

Vec Context::unit(const Vec& v) const {
    if (auto result = normalized(v)) return *result;
    error("零向量或非有限向量无法归一化");
}

void bind_vectors(py::module_& m) {
    py::class_<VectorBlock>(m, "VectorBlock")
        .def(py::init<Index, const Code&, const std::vector<Index>&>())
        .def("__call__", &VectorBlock::run);
}
} // namespace vela3d::model
