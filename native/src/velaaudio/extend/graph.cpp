// Only fully native graphs enter this module. The caller has already charged
// the VM budget and may safely retry with the reference renderer on decline.
#include "velaaudio/core/pcm.hpp"
#include "velaaudio/extend/graph.hpp"

#include <pybind11/pybind11.h>

#include <iterator>
#include <string>
#include <string_view>

namespace py = pybind11;

namespace velaaudio::extend {
namespace {

// w: wave, m: mono wave, p: scalar constant or mono parameter, c: constant.
struct Signature {
    std::string_view name;
    Op op;
    std::string_view args;
};

constexpr Signature signatures[] = {
    {"expr", Op::expr, ""},
    {"sine", Op::sine, "p"}, {"saw", Op::saw, "p"}, {"square", Op::square, "pp"},
    {"triangle", Op::triangle, "p"}, {"white", Op::white, "c"}, {"pink", Op::pink, "c"},
    {"sample", Op::sample, "c"}, {"envelope", Op::envelope, ""}, {"adsr", Op::adsr, "ccccc"},
    {"gain", Op::gain, "wp"}, {"fade", Op::fade, "wccc"}, {"mix", Op::mix, "w"},
    {"pan", Op::pan, "mp"}, {"stereo", Op::stereo, "mm"},
    {"lowpass", Op::lowpass, "wpp"}, {"highpass", Op::highpass, "wpp"},
    {"bandpass", Op::bandpass, "wpp"}, {"notch", Op::notch, "wpp"},
    {"delay", Op::delay, "wccc"}, {"reverb", Op::reverb, "wcc"},
    {"compress", Op::compress, "wcccc"}, {"limit", Op::limit, "wc"},
    {"distort", Op::distort, "wc"}
};

double scalar(py::handle x) {
    core::require(PyFloat_CheckExact(x.ptr()));
    const double v = PyFloat_AS_DOUBLE(x.ptr());
    core::require(std::isfinite(v));
    return v;
}

py::sequence sequence(py::handle x) {
    core::require(PyTuple_CheckExact(x.ptr()) || PyList_CheckExact(x.ptr()));
    return py::reinterpret_borrow<py::sequence>(x);
}

MathOp operation(py::handle x, std::size_t arity) {
    static constexpr struct {
        std::string_view name;
        std::size_t arity;
        MathOp op;
    } operators[] = {
        {"+", 2, MathOp::add}, {"-", 2, MathOp::sub}, {"*", 2, MathOp::mul},
        {"/", 2, MathOp::div}, {"neg", 1, MathOp::neg}, {"abs", 1, MathOp::abs},
        {"exp", 1, MathOp::exp}, {"min", 2, MathOp::min}, {"max", 2, MathOp::max},
        {"sin", 1, MathOp::sin}, {"cos", 1, MathOp::cos},
        {"noise", 1, MathOp::noise}, {"noise", 2, MathOp::seeded_noise}
    };
    core::require(PyUnicode_CheckExact(x.ptr()));
    for (const auto& entry : operators)
        if (entry.arity == arity && PyUnicode_CompareWithASCIIString(x.ptr(), entry.name.data()) == 0)
            return entry.op;
    throw core::Decline{};
}

Slot slot(py::handle x, std::size_t limit) {
    core::require(PyLong_CheckExact(x.ptr()));
    int overflow = 0;
    const auto n = PyLong_AsLongLongAndOverflow(x.ptr(), &overflow);
    core::require(!overflow && n >= 0 && static_cast<std::uint64_t>(n) < limit);
    return static_cast<Slot>(n);
}

// Enforce an additional aggregate cap at the extension boundary, even for
// direct Python callers or repeated aliases of a large table.
struct Input {
    std::size_t remaining = 1u << 30;
    std::vector<py::buffer_info> buffers;

    void reserve(std::size_t count, std::size_t width) {
        core::require(count <= remaining / width);
        remaining -= count * width;
    }

    void expression(Node& node, py::handle data) {
        const auto fields = sequence(data);
        core::require(py::len(fields) == 3);
        const auto values = sequence(fields[0]);
        const auto code = sequence(fields[1]);
        const auto outputs = sequence(fields[2]);
        const auto count = py::len(values);
        core::require(count >= 2 && py::len(code) <= count - 2);
        core::require(py::len(outputs) == 1 || py::len(outputs) == 2);
        reserve(count, sizeof(double));
        reserve(py::len(code), sizeof(Instruction));
        Expression& expr = node.expression;
        expr.values.reserve(count);
        expr.code.reserve(py::len(code));
        for (auto v : values) expr.values.push_back(scalar(v));
        Slot last = 1;
        for (auto item : code) {
            const auto ins = sequence(item);
            core::require(py::len(ins) == 3);
            const auto dst = slot(ins[0], count);
            core::require(dst > last);
            last = dst;
            const auto src = sequence(ins[2]);
            const auto op = operation(ins[1], py::len(src));
            const auto a = slot(src[0], dst);
            const auto b = py::len(src) == 2 ? slot(src[1], dst) : a;
            expr.code.push_back({op, dst, a, b});
        }
        node.channels = static_cast<int>(py::len(outputs));
        expr.left = slot(outputs[0], count);
        expr.right = node.channels == 2 ? slot(outputs[1], count) : expr.left;
    }

    void packed_sample(Node& node, py::handle data) {
        // Keep the export alive across GIL-free rendering. A readonly view
        // alone could still alias mutable storage, so require a bytes owner.
        try {
            buffers.push_back(py::reinterpret_borrow<py::buffer>(data).request());
        } catch (const py::error_already_set& error) {
            if (error.matches(PyExc_ValueError) || error.matches(PyExc_BufferError))
                throw core::Decline{};
            throw;
        }
        const auto& view = buffers.back();
        const auto owner = PyMemoryView_GET_BASE(data.ptr());
        core::require(owner && PyBytes_CheckExact(owner) && view.readonly);
        core::require(view.ptr && PyBuffer_IsContiguous(view.view(), 'C'));
        core::require(view.ndim == 1 || (view.ndim == 2 && view.shape[1] == 2));
        core::require(view.shape[0] > 0);
        node.pcm_float32 = view.item_type_is_equivalent_to<float>();
        core::require(node.pcm_float32 || view.item_type_is_equivalent_to<double>());
        node.channels = static_cast<int>(view.ndim);
        node.pcm_frames = static_cast<std::size_t>(view.shape[0]);
        reserve(node.pcm_frames, sizeof(core::Frame));
        core::require(view.view()->len == view.shape[0] * node.channels * view.itemsize);
        // The bridge checks the complete input once. Render validates each
        // sample node's output, including nonfinite interpolation results.
        node.pcm = static_cast<const char*>(view.ptr);
    }

    void table(Node& node, py::handle data) {
        if (node.op == Op::sample && PyMemoryView_Check(data.ptr()))
            return packed_sample(node, data);
        auto rows = sequence(data);
        const auto n = py::len(rows);
        core::require(n > 0);
        reserve(n, sizeof(core::Frame));
        node.data.reserve(n);
        const bool pairs = !PyFloat_CheckExact(rows[0].ptr());
        if (node.op == Op::envelope) core::require(pairs);
        else if (pairs) node.channels = 2;
        for (auto row : rows) {
            if (!pairs) {
                node.data.push_back(core::mono(scalar(row)));
                continue;
            }
            auto values = sequence(row);
            core::require(py::len(values) == 2);
            const core::Frame pair{scalar(values[0]), scalar(values[1])};
            if (node.op == Op::envelope && !node.data.empty())
                core::require(pair[0] > node.data.back()[0]);
            node.data.push_back(pair);
        }
    }

    void setup(Node& node, py::handle data, int rate) {
        auto p = [&](int i) { return node.p(i); };
        switch (node.op) {
        case Op::expr:
            expression(node, data);
            break;
        case Op::white: case Op::pink:
            core::require(p(0) >= 0 && p(0) < 0x1p53 && std::floor(p(0)) == p(0));
            break;
        case Op::stereo: case Op::pan:
            node.channels = 2;
            break;
        case Op::sample: case Op::envelope:
            table(node, data);
            break;
        case Op::limit:
            core::require(p(1) > 0);
            break;
        case Op::compress:
            core::require(p(2) >= 1 && p(3) >= 0 && p(4) >= 0);
            node.attack = p(3) ? std::exp(-1 / (p(3) * rate)) : 0;
            node.release = p(4) ? std::exp(-1 / (p(4) * rate)) : 0;
            break;
        case Op::delay: {
            core::require(p(1) > 0 && p(1) <= 10);
            const auto length = std::max<std::size_t>(1, std::size_t(rate * p(1) + .5));
            reserve(length, sizeof(core::Frame));
            node.lines.push_back({std::vector<core::Frame>(length), p(2)});
            break;
        }
        case Op::reverb:
            core::require(p(1) > 0);
            for (double seconds : {.0297, .0371, .0411, .0437}) {
                const auto length = std::size_t(rate * seconds + .5);
                const double fb = std::exp(std::log(.001) * length / (p(1) * rate));
                reserve(length, sizeof(core::Frame));
                node.lines.push_back({std::vector<core::Frame>(length), fb});
            }
            break;
        default:
            break;
        }
    }

    void decode(std::span<Node> nodes, py::handle definition, int rate) {
        const auto fields = sequence(definition);
        core::require(py::len(fields) == 3 && PyUnicode_CheckExact(fields[0].ptr()));
        const auto name = py::cast<std::string>(fields[0]);
        const auto args = sequence(fields[1]);
        const auto n = py::len(args);
        const auto end = std::end(signatures);
        auto sig = std::find_if(std::begin(signatures), end,
                                [&](auto& s) { return s.name == name; });
        core::require(sig != end);
        Node& node = nodes.back();
        node.op = sig->op;
        core::require(node.op == Op::mix ? n > 0 : n == sig->args.size());
        reserve(n, sizeof(Argument));
        node.args.reserve(n);
        for (std::size_t i = 0; i < n; ++i) {
            const char kind = sig->args[node.op == Op::mix ? 0 : i];
            const auto arg = args[i];
            if (PyLong_CheckExact(arg.ptr())) {
                core::require(kind != 'c');
                const auto index = PyLong_AsSsize_t(arg.ptr());
                if (PyErr_Occurred()) throw py::error_already_set();
                core::require(index >= 0 && std::size_t(index) < nodes.size() - 1);
                const Node& source = nodes[std::size_t(index)];
                core::require(kind == 'w' || source.channels == 1);
                node.channels = std::max(node.channels, source.channels);
                node.args.push_back({&source.output, 0});
            } else {
                core::require(kind == 'p' || kind == 'c');
                node.args.push_back({nullptr, scalar(arg)});
            }
        }
        setup(node, fields[2], rate);
    }
};

py::object render_graph(py::handle raw, std::size_t frames, int rate) {
    try {
        core::require(rate == 44100 || rate == 48000);
        const auto definitions = sequence(raw);
        const auto count = py::len(definitions);
        core::require(count > 0 && frames > 0 && frames <= 16000000);
        Input input;
        input.reserve(count, sizeof(Node));
        std::vector<Node> nodes(count);
        for (std::size_t i = 0; i < count; ++i)
            input.decode(std::span<Node>(nodes).first(i + 1), definitions[i], rate);
        const auto channels = nodes.back().channels;
        input.reserve(frames, channels * sizeof(float));
        const auto size = frames * channels * sizeof(float);
        auto buffer = py::reinterpret_steal<py::bytes>(PyBytes_FromStringAndSize(nullptr, size));
        if (!buffer) throw py::error_already_set();
        char* pcm = PyBytes_AS_STRING(buffer.ptr());
        {
            py::gil_scoped_release release;
            render(nodes, frames, rate, pcm);
        }
        return py::make_tuple(channels, buffer);
    } catch (const core::Decline&) {
        return py::none();
    }
}

} // namespace

void bind_graph(py::module_& m) {
    m.attr("packed_pcm") = true;
    m.def("render", &render_graph, py::arg("nodes"), py::arg("frames"), py::arg("rate"));
}

} // namespace velaaudio::extend
