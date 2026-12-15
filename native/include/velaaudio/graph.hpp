#pragma once

#include "expression.hpp"

#include <cstring>
#include <span>

namespace velaaudio {

enum class Op {
    expr, sine, saw, square, triangle, white, pink, envelope, adsr, sample,
    gain, fade, mix, pan, stereo, lowpass, highpass, bandpass, notch,
    delay, reverb, compress, limit, distort
};

// The graph is sized once before linking. References point into earlier
// nodes' output slots, so fan-out reads the same value within each frame.
struct Argument {
    const Frame* source{};
    double literal{};
    double value() const { return source ? (*source)[0] : literal; }
};

inline Frame scale(Frame x, double gain) {
    return {x[0] * gain, x[1] * gain};
}

struct Node {
    Op op;
    int channels = 1;
    Frame output{};
    std::vector<Argument> args;
    std::vector<Frame> data;
    std::size_t segment{};
    Expression expression;
    Oscillator oscillator;
    PinkNoise pink;
    Filter filter;
    std::vector<Delay> lines;
    double attack{}, release{}, level = 1;

    double p(std::size_t i) const { return args[i].value(); }

    double tone(double seconds, double rate) {
        const double freq = p(0);
        require(freq >= 0 && freq <= rate / 2);
        const double dt = freq / rate;
        const double t = args[0].source ? oscillator.advance(dt) : wrap(seconds * freq);
        if (op == Op::sine) return std::sin(2 * std::numbers::pi * t);
        if (op == Op::saw) return 2 * t - 1 - blep(t, dt);
        if (op == Op::square) {
            const double duty = p(1);
            require(duty > 0 && duty < 1);
            const double edge = t - duty;
            return (edge < 0 ? 1 : -1) + blep(t, dt)
                   - blep(edge < 0 ? edge + 1 : edge, dt);
        }
        const double y = 1 - 4 * std::abs(t - .5);
        const double edge = t < .5 ? t + .5 : t - .5;
        return y + (4 * dt / 3) * (blamp(t, dt) - blamp(edge, dt));
    }

    double adsr(double s) const {
        const double d = p(0), a = p(1), decay = p(2), sustain = p(3), r = p(4);
        if (s >= d) return 0;
        if (s < a) return s / a;
        if (s < a + decay) return 1 + (sustain - 1) * ((s - a) / decay);
        if (s < d - r) return sustain;
        return sustain * ((d - s) / r);
    }

    double envelope(double s) {
        if (s <= data.front()[0]) return data.front()[1];
        while (segment + 1 < data.size() && data[segment + 1][0] <= s)
            ++segment;
        if (segment + 1 == data.size()) return data.back()[1];
        const auto [t0, y0] = data[segment];
        const auto [t1, y1] = data[segment + 1];
        const double u = (s - t0) / (t1 - t0);
        return y0 * (1 - u) + y1 * u;
    }

    Frame sample(double s, std::size_t n, double rate) const {
        if (p(0) == rate) return n < data.size() ? data[n] : Frame{};
        const double t = s * p(0);
        if (!(t >= 0 && t < double(data.size()))) return {};
        const auto i = static_cast<std::size_t>(t);
        const double u = t - double(i);
        const auto a = data[i], b = i + 1 < data.size() ? data[i + 1] : Frame{};
        return {a[0] * (1 - u) + b[0] * u, a[1] * (1 - u) + b[1] * u};
    }

    Frame process(double seconds, std::size_t n, double rate) {
        switch (op) {
        case Op::expr:
            return expression.process(seconds, n);
        case Op::sine: case Op::saw: case Op::square: case Op::triangle:
            return mono(tone(seconds, rate));
        case Op::white: case Op::pink: {
            const auto seed = static_cast<std::uint64_t>(p(0));
            return mono(op == Op::white ? noise(n, seed) : pink.process(n, seed));
        }
        case Op::sample:
            return sample(seconds, n, rate);
        case Op::adsr:
            return mono(adsr(seconds));
        case Op::envelope:
            return mono(envelope(seconds));
        case Op::mix: {
            Frame y{};
            for (const auto& arg : args) {
                y[0] += (*arg.source)[0];
                y[1] += (*arg.source)[1];
            }
            return y;
        }
        case Op::stereo:
            return {p(0), p(1)};
        case Op::pan: {
            const double pos = p(1);
            require(pos >= -1 && pos <= 1);
            return {p(0) * std::sqrt((1 - pos) / 2), p(0) * std::sqrt((1 + pos) / 2)};
        }
        default:
            break;
        }

        const Frame x = *args[0].source;
        switch (op) {
        case Op::gain:
            return scale(x, p(1));
        case Op::fade: {
            const double d = p(1), a = p(2), r = p(3);
            if (seconds >= d) return scale(x, 0);
            return scale(x, std::min({1., a ? seconds / a : 1., r ? (d - seconds) / r : 1.}));
        }
        case Op::lowpass: case Op::highpass: case Op::bandpass: case Op::notch: {
            filter.tune(p(1), p(2), rate);
            Frame y;
            for (int c = 0; c < channels; ++c) {
                const auto [low, band] = filter.bands(x[c], c);
                if (op == Op::lowpass) y[c] = low;
                else if (op == Op::bandpass) y[c] = band;
                else if (op == Op::notch) y[c] = x[c] - band;
                else y[c] = x[c] - band - low;
            }
            return channels == 1 ? mono(y[0]) : y;
        }
        case Op::delay: case Op::reverb: {
            Frame wet{};
            for (auto& line : lines) {
                const Frame echo = line.process(n, x);
                wet[0] += echo[0];
                wet[1] += echo[1];
            }
            const double mix = args.back().value();
            if (op == Op::reverb) wet = scale(wet, .25);
            return {x[0] * (1 - mix) + wet[0] * mix, x[1] * (1 - mix) + wet[1] * mix};
        }
        case Op::compress: {
            const double peak = std::max(std::abs(x[0]), std::abs(x[1]));
            const double excess = peak ? 20 * std::log10(peak) - p(1) : 0;
            const double target = excess > 0 ? std::pow(10., (1 / p(2) - 1) * excess / 20) : 1.;
            level = target + (level - target) * (target < level ? attack : release);
            return scale(x, level);
        }
        case Op::limit:
            return {std::clamp(x[0], -p(1), p(1)), std::clamp(x[1], -p(1), p(1))};
        case Op::distort:
            return {std::tanh(x[0] * p(1)), std::tanh(x[1] * p(1))};
        default:
            throw Decline{};
        }
    }
};

// No VM calls, allocations, or Python object access inside the render loop.
inline void render(std::span<Node> nodes, std::size_t frames, double rate, char* pcm) {
    for (std::size_t n = 0; n < frames; ++n) {
        const double seconds = double(n) / rate;
        for (auto& node : nodes) {
            node.output = node.process(seconds, n, rate);
            require(std::isfinite(node.output[0]) && std::isfinite(node.output[1]));
        }
        const Node& last = nodes.back();
        for (int c = 0; c < last.channels; ++c) {
            const float value = static_cast<float>(last.output[c]);
            require(std::isfinite(value));
            std::memcpy(pcm, &value, sizeof(value));
            pcm += sizeof(value);
        }
    }
}

} // namespace velaaudio
