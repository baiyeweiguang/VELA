#pragma once

#include <array>
#include <cmath>
#include <cstddef>
#include <cstring>

namespace velaaudio::core {

// Allow the VM to retry a pure render and report the exact sample that failed.
struct Decline {};
inline void require(bool ok) {
    if (!ok) throw Decline{};
}

using Frame = std::array<double, 2>;
inline Frame mono(double x) { return {x, x}; }

inline void validate(const Frame& frame) {
    require(std::isfinite(frame[0]) && std::isfinite(frame[1]));
}

// Input bytes may start at an unaligned slice offset.
template <typename T>
inline Frame read_frame(const char* pcm, std::size_t index, int channels) {
    const auto src = pcm + index * channels * sizeof(T);
    T left, right;
    std::memcpy(&left, src, sizeof(T));
    if (channels == 1) return mono(left);
    std::memcpy(&right, src + sizeof(T), sizeof(T));
    return {left, right};
}

// Keep computations in binary64 until a frame reaches the interleaved PCM
// buffer. A finite double can still overflow at the binary32 boundary.
inline void write_frame(char*& pcm, const Frame& frame, int channels) {
    for (int c = 0; c < channels; ++c) {
        const float value = static_cast<float>(frame[c]);
        require(std::isfinite(value));
        std::memcpy(pcm, &value, sizeof(value));
        pcm += sizeof(value);
    }
}

} // namespace velaaudio::core
