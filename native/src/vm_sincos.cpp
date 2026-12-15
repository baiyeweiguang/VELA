// Match vela/rotation.py, including rounding of the intermediate corrections.
// This fixed-size path needs 160 fractional bits only for |x| < 2^24. Larger
// inputs use the reference implementation's full 1280-bit range reduction.
#include "velavm/sincos.hpp"
#include <pybind11/pybind11.h>

#include <algorithm>
#include <array>
#include <bit>
#include <cfenv>
#include <cmath>
#include <cstdint>
#include <utility>

namespace velavm {
namespace py = pybind11;
namespace {
using Word = std::uint32_t;
using Wide = std::uint64_t;
template<std::size_t N> using Words = std::array<Word, N>;

// Little endian two's complement. Products multiply unsigned magnitudes only.
using Fixed = Words<6>;
constexpr Fixed one{0, 0, 0, 0, 0, 1};
constexpr Fixed half_pi{0x52049c11, 0x01b839a2, 0x898cc517, 0x42d18469, 0x921fb544, 1};

template<std::size_t N>
bool negative(const Words<N>& v) { return v.back() >> 31; }

template<std::size_t N>
Words<N> negate(Words<N> v) {
    Wide carry = 1;
    for (auto& w : v) {
        carry += ~w;
        w = Word(carry);
        carry >>= 32;
    }
    return v;
}

template<std::size_t N>
Words<N> add(Words<N> a, const Words<N>& b) {
    Wide carry = 0;
    for (std::size_t i = 0; i < N; ++i) {
        carry += Wide(a[i]) + b[i];
        a[i] = Word(carry);
        carry >>= 32;
    }
    return a;
}

template<std::size_t N, std::size_t M>
Words<N + M> product(const Words<N>& a, const Words<M>& b) {
    Words<N + M> out{};
    for (std::size_t i = 0; i < N; ++i) {
        if (!a[i]) continue;
        Wide carry = 0;
        for (std::size_t j = 0; j < M; ++j) {
            carry += Wide(a[i]) * b[j] + out[i + j];
            out[i + j] = Word(carry);
            carry >>= 32;
        }
        out[i + M] = Word(carry);
    }
    return out;
}

Fixed fixed(double v) {
    Fixed out{};
    double f = std::abs(v);
    for (int i = 5; i >= 0 && f != 0; --i) {
        out[i] = Word(f);
        f = (f - out[i]) * 0x1p32;
    }
    return v < 0 ? negate(out) : out;
}

template<std::size_t N>
bool low_bits(const Words<N>& v, int bits) {
    int i = bits / 32;
    return (v[i] & ((1u << (bits % 32)) - 1)) ||
        std::any_of(v.begin(), v.begin() + i, [](Word w) { return w != 0; });
}

// Python's integer true division by a power of two rounds once to nearest
// binary64 with ties to even. Keep the top 53 bits plus a guard and sticky bit.
template<std::size_t N>
double number(Words<N> v, int precision = 160) {
    bool sign = negative(v);
    if (sign) v = negate(v);
    int i = N - 1;
    while (i && !v[i]) --i;
    int shift = std::max(0, i * 32 + int(std::bit_width(v[i])) - 53);
    int j = shift / 32, n = shift % 32;
    Wide top = (v[j] | (Wide(v[j + 1]) << 32)) >> n;
    if (n && j + 2 < int(N)) top |= Wide(v[j + 2]) << (64 - n);
    if (shift) {
        const int guard = shift - 1;
        if ((v[guard / 32] >> (guard % 32)) & 1)
            top += (top & 1) || low_bits(v, guard);
    }
    return std::ldexp(sign ? -double(top) : double(top), shift - precision);
}

struct Pair { Fixed s, c; };

// Both series use the same exact square. |x| < 1, so the square and
// each product after scaling need only their fractional words.
Pair series(Fixed x) {
    const bool neg = negative(x);
    const auto mag = neg ? negate(x) : x;
    Words<5> fraction;
    std::copy_n(mag.begin(), fraction.size(), fraction.begin());
    const auto square = product(fraction, fraction);
    auto evaluate = [&](bool sine) {
        bool sign = sine && neg;
        auto sum = sine ? x : one;
        auto term = sine ? mag : one;
        Word order = sine;
        while (term[0] > 1 || std::any_of(term.begin() + 1, term.end(), [](Word w) { return w != 0; })) {
            order += 2;
            const Word den = order * (order - 1);
            const auto p = product(term, square);
            // -floor(term*x*x / (2^320 * den)). On the negative branch round
            // the magnitude up if either the shift or the division lost bits.
            Wide rem = 0;
            term[5] = 0;
            for (int i = 4; i >= 0; --i) {
                Wide dividend = (rem << 32) | p[i + 10];
                term[i] = Word(dividend / den);
                rem = dividend % den;
            }
            if (sign && (rem || low_bits(p, 320))) term = add(term, Fixed{1});
            sign = !sign;
            sum = add(sum, sign ? negate(term) : term);
        }
        return sum;
    };
    return {evaluate(true), evaluate(false)};
}

const Pair& grid_pair(int index) {
    static const auto table = [] {
        std::array<Pair, 203> pairs{};
        for (int i = -101; i <= 101; ++i) {
            auto x = fixed(i / 128.0);
            pairs[i + 101] = series(x);
        }
        return pairs;
    }();
    return table[index + 101];
}

double combine(Fixed base, Fixed slope, Fixed delta, double versine) {
    const double head = number(base);
    const double correction = number(add(base, negate(fixed(head)))) - head * versine;
    Words<12> residual{};
    auto c = fixed(correction);
    std::copy(c.begin(), c.end(), residual.begin() + 5);
    if (negative(c)) residual.back() = ~Word(0);
    bool sign = negative(slope) != negative(delta);
    auto p = product(negative(slope) ? negate(slope) : slope, negative(delta) ? negate(delta) : delta);
    return head + number(add(residual, sign ? negate(p) : p), 320);
}
}  // namespace

std::pair<double, double> sincos_pair(double angle) {
    const double a = std::abs(angle);
    if (a < 0x1p-27) return {angle, 1.0};
    if (!(a < 0x1p24) || std::fegetround() != FE_TONEAREST) {
        auto pair = py::module_::import("vela.rotation").attr("sincos")(angle).cast<py::tuple>();
        return {pair[0].cast<double>(), pair[1].cast<double>()};
    }
    const Word quadrant = Word(std::nearbyint(a / 0x1.921fb54442d18p0));
    const auto full = product(Words<1>{quadrant}, half_pi);
    Fixed offset;
    std::copy_n(full.begin(), offset.size(), offset.begin());
    Fixed x = add(fixed(a), negate(offset));
    auto mag = negative(x) ? negate(x) : x;
    double s, c;
    if (mag[4] < (1u << 29)) {
        const auto pair = series(x);
        s = number(pair.s);
        c = number(pair.c);
    } else {
        int index = int(std::nearbyint(number(x, 153)));
        auto [u, v] = grid_pair(index);
        auto d = add(x, negate(fixed(index / 128.0)));
        const auto pair = series(d);
        auto delta = fixed(number(pair.s));
        auto versine = number(add(one, negate(pair.c)));
        s = combine(u, v, delta, versine);
        c = combine(v, negate(u), delta, versine);
    }
    switch (quadrant % 4) {
        case 1: std::swap(s, c); c = -c; break;
        case 2: s = -s; c = -c; break;
        case 3: std::swap(s, c); s = -s; break;
    }
    return {angle < 0 ? -s : s, c};
}

py::tuple sincos(double angle) {
    auto [s, c] = sincos_pair(angle);
    return py::make_tuple(s, c);
}
}  // namespace velavm
