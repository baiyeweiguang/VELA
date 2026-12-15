#pragma once

#include <pybind11/pybind11.h>

#include <cstdint>

#if defined(_WIN32)
#  include <windows.h>
// The SDK's legacy pointer macros collide with Camera::near and Camera::far.
#  undef near
#  undef far
#elif defined(__APPLE__) || defined(__linux__)
#  include <pthread.h>
#endif

namespace velavm {
namespace detail {
struct StackBounds {
    std::uintptr_t low, high;
};

inline StackBounds stack_bounds(std::uintptr_t here) noexcept {
    StackBounds bounds{};
#if defined(_WIN32)
    // The reservation extends below the currently committed pages.
    ULONG_PTR low = 0, high = 0;
    GetCurrentThreadStackLimits(&low, &high);
    bounds = {low, high};
#elif defined(__APPLE__)
    const auto thread = pthread_self();
    const auto top = reinterpret_cast<std::uintptr_t>(pthread_get_stackaddr_np(thread));
    bounds = {top - pthread_get_stacksize_np(thread), top};
#elif defined(__linux__)
    pthread_attr_t attr;
    if (pthread_getattr_np(pthread_self(), &attr) == 0) {
        void* base = nullptr;
        std::size_t size = 0;
        if (pthread_attr_getstack(&attr, &base, &size) == 0) {
            bounds.low = reinterpret_cast<std::uintptr_t>(base);
            bounds.high = bounds.low + size;
        }
        pthread_attr_destroy(&attr);
    }
#endif
    if (bounds.low && bounds.low <= here && here < bounds.high) return bounds;
    // E.g. /proc may be inaccessible on Linux. Still bound relative growth.
    constexpr std::uintptr_t fallback = 256 * 1024;
    return {here - fallback, here + fallback};
}
}  // namespace detail

// All supported targets have downward-growing stacks. Cache actual bounds per
// thread, refreshing when a fiber switches stacks. Leave room for the next
// Python callback and for unwinding through pybind11 and the host interpreter.
inline bool stack_exhausted() noexcept {
#if defined(__GNUC__) || defined(__clang__)
    // ASan can put address-taken locals on a fake stack. The current frame
    // still identifies the real stack even with use-after-return checks.
    const auto here = reinterpret_cast<std::uintptr_t>(__builtin_frame_address(0));
#else
    char marker;
    const auto here = reinterpret_cast<std::uintptr_t>(&marker);
#endif
    static thread_local detail::StackBounds bounds{};
    if (here < bounds.low || here >= bounds.high) bounds = detail::stack_bounds(here);
    constexpr std::uintptr_t reserve = 96 * 1024;
    return here - bounds.low <= reserve;
}

inline void check_stack() {
    if (stack_exhausted()) {
        // Compiler._compile maps both VM and Python recursion failures to E_BUDGET.
        PyErr_SetString(PyExc_RecursionError, "VELA VM stack limit");
        throw pybind11::error_already_set();
    }
}
}  // namespace velavm
