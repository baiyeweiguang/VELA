#pragma once

#include <array>
#include <bit>
#include <cmath>
#include <cstdint>
#include <utility>

namespace vela3d::model {

// Exact signs for short sums of binary64 products. Scaling by 2^1074 makes
// every finite operand an integer of at most 2098 bits. A 53-bit mantissa
// fits four base-2^14 limbs. For a triple product at most 12 partial products
// hit one digit, so the six determinant terms fit int64 even with 13 shift
// bits (12 * 6 * 2^(3*14+13) < 2^62). No platform-specific wide integers.
template<unsigned N>
struct ExactSum {
    static_assert(N == 2 || N == 3);
    std::array<std::int64_t, (2098 * N + 13) / 14 + 1> digits{};

    static auto split(double x) {
        constexpr std::uint64_t hidden = std::uint64_t{1} << 52;
        auto bits = std::bit_cast<std::uint64_t>(std::abs(x));
        auto exponent = static_cast<unsigned>(bits >> 52);
        return std::pair{(bits & (hidden - 1)) | (exponent ? hidden : 0),
                         exponent ? exponent - 1 : 0u};
    }

    static std::int64_t limb(std::uint64_t mantissa, unsigned i) {
        return (mantissa >> (14 * i)) & 0x3fff;
    }

    void add_product(double x, double y, int coefficient) requires (N == 2) {
        if (x == 0 || y == 0) return;
        auto [a, ax] = split(x);
        auto [b, bx] = split(y);
        const unsigned shift = ax + bx;
        if (std::signbit(x) != std::signbit(y)) coefficient = -coefficient;
        const auto scale = coefficient * (std::int64_t{1} << (shift % 14));
        for (unsigned i = 0; i < 4; ++i)
            for (unsigned j = 0; j < 4; ++j)
                digits[shift / 14 + i + j] += scale * limb(a, i) * limb(b, j);
    }

    void add_product(double x, double y, double z, int coefficient) requires (N == 3) {
        if (x == 0 || y == 0 || z == 0) return;
        auto [a, ax] = split(x);
        auto [b, bx] = split(y);
        auto [c, cx] = split(z);
        const unsigned shift = ax + bx + cx;
        if (std::signbit(x) ^ std::signbit(y) ^ std::signbit(z)) coefficient = -coefficient;
        const auto scale = coefficient * (std::int64_t{1} << (shift % 14));
        for (unsigned i = 0; i < 4; ++i)
            for (unsigned j = 0; j < 4; ++j)
                for (unsigned k = 0; k < 4; ++k)
                    digits[shift / 14 + i + j + k] +=
                        scale * limb(a, i) * limb(b, j) * limb(c, k);
    }

    int sign() const {
        std::int64_t carry = 0;
        bool nonzero = false;
        for (auto d : digits) {
            carry += d;
            nonzero |= (carry & 0x3fff) != 0;
            carry >>= 14;
        }
        return carry < 0 ? -1 : static_cast<int>(nonzero);
    }
};

}  // namespace vela3d::model
