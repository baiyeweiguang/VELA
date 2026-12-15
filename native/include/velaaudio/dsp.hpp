#pragma once

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <numbers>
#include <vector>

namespace velaaudio {

// Signal original VM to replay a pure plan with full sample diagnostics.
struct Decline {};
inline void require(bool ok) {
    if (!ok) throw Decline{};
}

using Frame = std::array<double, 2>;
inline Frame mono(double x) { return {x, x}; }

// Same unsigned SplitMix64 positions and 53-bit conversion as vela.audio.noise.
inline double noise(std::uint64_t n, std::uint64_t seed) {
    std::uint64_t z = seed + (n + 1) * UINT64_C(0x9e3779b97f4a7c15);
    z = (z ^ (z >> 30)) * UINT64_C(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)) * UINT64_C(0x94d049bb133111eb);
    return double((z ^ (z >> 31)) >> 11) * 0x1p-52 - 1;
}

inline double wrap(double phase) {
    return phase - std::floor(phase);
}

// Local polynomial corrections for discontinuities in value (BLEP) and
// slope (BLAMP). dt is the instantaneous phase increment in cycles.
inline double blep(double phase, double dt) {
    if (phase < dt) {
        const double x = phase / dt - 1;
        return -x * x;
    }
    if (phase > 1 - dt) {
        const double x = (phase - 1) / dt + 1;
        return x * x;
    }
    return 0;
}

inline double blamp(double phase, double dt) {
    if (dt == 0) return 0;
    const double x = std::max(0.0, 1 - std::min(phase, 1 - phase) / dt);
    return x * x * x;
}

// Trapezoidal state-variable filter. The two integrators have independent
// histories per channel. Recompute the shared coefficients only on modulation.
struct Filter {
    double frequency = -1, resonance = -1, k{}, a1{}, a2{}, a3{};
    Frame z1{}, z2{};

    void tune(double freq, double q, double rate) {
        require(freq > 0 && freq < rate / 2 && q >= .001 && q <= 1000);
        if (freq == frequency && q == resonance) return;
        frequency = freq;
        resonance = q;
        const double g = std::tan(std::numbers::pi * freq / rate);
        k = 1 / q;
        a1 = 1 / (1 + g * (g + k));
        a2 = g * a1;
        a3 = g * a2;
    }

    Frame bands(double x, std::size_t c) {
        const double v3 = x - z2[c];
        const double v1 = a1 * z1[c] + a2 * v3;
        const double v2 = z2[c] + a2 * z1[c] + a3 * v3;
        z1[c] = 2 * v1 - z1[c];
        z2[c] = 2 * v2 - z2[c];
        require(std::isfinite(z1[c]) && std::isfinite(z2[c]));
        return {v2, k * v1};
    }
};

struct Oscillator {
    double phase{};

    double advance(double dt) {
        const double p = phase;
        phase = wrap(phase + dt);
        return p;
    }
};

struct PinkNoise {
    std::array<double, 12> rows{};
    double process(std::size_t n, std::uint64_t seed) {
        if (n == 0) {
            for (std::size_t i = 0; i < rows.size(); ++i)
                rows[i] = noise(i, seed);
        }
        rows[std::countr_zero(n + 1) % rows.size()] = noise(12 + 2 * n, seed);
        double sum = 0;
        for (double x : rows) sum += x;
        return (sum + noise(13 + 2 * n, seed)) / 13;
    }
};

struct Delay {
    std::vector<Frame> buffer;
    double feedback{};

    Frame process(std::size_t n, Frame x) {
        auto& slot = buffer[n % buffer.size()];
        const Frame wet = slot;
        for (int c = 0; c < 2; ++c) {
            slot[c] = x[c] + feedback * wet[c];
            require(std::isfinite(slot[c]));
        }
        return wet;
    }
};

} // namespace velaaudio
