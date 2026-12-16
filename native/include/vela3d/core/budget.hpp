#pragma once

#include "vela3d/core/types.hpp"

#include <functional>
#include <limits>
#include <stdexcept>

namespace vela3d::core {
enum class ErrorCode { geometry, budget, internal };

struct Failure : std::runtime_error {
    ErrorCode code;
    SourceId at;
    const char* metric = nullptr;
    std::uint64_t used = 0;
    Failure(ErrorCode code, SourceId at, const std::string& message)
        : std::runtime_error(message), code(code), at(at) {}
};

using Count = std::uint64_t;
struct Limits {
    Count steps, allocation, string;
};

struct Budget {
    Limits limits;
    Count steps, allocated;
    std::function<bool()> cancelled;
    SourceId current = 0;
    std::size_t frame = 0;
    unsigned until_check = 1;

    // Polling is separate from logical charges. Long numerical loops also
    // call poll() where the reference implementation bills a single batch.
    void poll(SourceId at) {
        current = at;
        if (--until_check == 0) {
            until_check = 2048;
            if (cancelled && cancelled())
                throw Failure(ErrorCode::budget, at, "Compilation canceled");
        }
    }

    [[noreturn]] static void exceeded(SourceId at, const char* metric, Count used) {
        Failure failure(ErrorCode::budget, at, std::string("Budget exceeded for ") + metric);
        failure.metric = metric;
        failure.used = used;
        throw failure;
    }

    void charge(SourceId at, Count work = 1, Count bytes = 0) {
        constexpr auto max = std::numeric_limits<Count>::max();
        if (work > max - steps || bytes > max - allocated)
            throw Failure(ErrorCode::budget, at, "3D operation counter overflow");
        steps += work;
        allocated += bytes;
        if (steps > limits.steps) exceeded(at, "steps", steps);
        if (allocated > limits.allocation) exceeded(at, "allocation", allocated);
        poll(at);
    }

    void check_length(SourceId at, Count length) const {
        if (length > limits.string)
            exceeded(at, "string", length);
    }

    void string(SourceId at, Count length) {
        if (length > std::numeric_limits<Count>::max() / 4)
            exceeded(at, "string", length);
        charge(at, 1 + length / 64, 4 * length);
        if (length > limits.string)
            exceeded(at, "string", length);
    }
};
} // namespace vela3d::core
