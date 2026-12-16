#pragma once

#include "common/sincos.hpp"
#include "velaaudio/core/pcm.hpp"
#include "velaaudio/extend/dsp.hpp"

#include <cfenv>

namespace velaaudio::extend {

// Pure, straight-line subset of vela.vm.numeric.Plan. Every assigned register is
// written after its operands, so only slots 0 (s) and 1 (n) need resetting.
enum class MathOp {
    add, sub, mul, div, neg, abs, exp, min, max, sin, cos, noise, seeded_noise
};

using Slot = std::uint32_t;
struct Instruction {
    MathOp op;
    Slot dst, a, b;

    double evaluate(double x, double y) const {
        switch (op) {
        case MathOp::add: return x + y;
        case MathOp::sub: return x - y;
        case MathOp::mul: return x * y;
        case MathOp::div:
            core::require(y != 0);
            return x / y;
        case MathOp::neg: return -x;
        case MathOp::abs: return std::abs(x);
        case MathOp::exp: return std::exp(x);
        case MathOp::min:
            return x == y ? (std::signbit(x) ? x : y) : std::min(x, y);
        case MathOp::max:
            return x == y ? (std::signbit(x) ? y : x) : std::max(x, y);
        case MathOp::sin: case MathOp::cos: {
            // The large-angle and non-default rounding paths use Python,
            // which cannot run in the GIL-free audio loop.
            core::require(std::abs(x) < 0x1p24 && std::fegetround() == FE_TONEAREST);
            const auto [s, c] = vela::common::sincos_pair(x);
            return op == MathOp::sin ? s : c;
        }
        case MathOp::noise: case MathOp::seeded_noise:
            if (op == MathOp::noise) y = 0;
            core::require(x >= 0 && x < 0x1p53 && std::floor(x) == x);
            core::require(y >= 0 && y < 0x1p53 && std::floor(y) == y);
            return noise(static_cast<std::uint64_t>(x), static_cast<std::uint64_t>(y));
        }
        throw core::Decline{};
    }
};

struct Expression {
    std::vector<double> values;
    std::vector<Instruction> code;
    Slot left{}, right{};

    core::Frame process(double seconds, std::size_t n) {
        values[0] = seconds;
        values[1] = double(n);
        for (const auto& instruction : code) {
            const double x = instruction.evaluate(values[instruction.a], values[instruction.b]);
            core::require(std::isfinite(x));
            values[instruction.dst] = x;
        }
        return {values[left], values[right]};
    }
};

} // namespace velaaudio::extend
