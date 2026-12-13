#pragma once

#include "types.hpp"

#include <functional>
#include <limits>
#include <stdexcept>

namespace vela3d {
enum class ErrorCode { geometry, budget, internal };

struct Failure : std::runtime_error {
    ErrorCode code;
    SourceId at;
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
                throw Failure(ErrorCode::budget, at, "已取消编译");
        }
    }

    void charge(SourceId at, Count work = 1, Count bytes = 0) {
        constexpr auto max = std::numeric_limits<Count>::max();
        if (work > max - steps || bytes > max - allocated)
            throw Failure(ErrorCode::budget, at, "三维执行计数溢出");
        steps += work;
        allocated += bytes;
        if (steps > limits.steps || allocated > limits.allocation)
            throw Failure(ErrorCode::budget, at, "超出执行步数或累计分配预算");
        poll(at);
    }

    void check_length(SourceId at, Count length) const {
        if (length > limits.string)
            throw Failure(ErrorCode::budget, at, "生成的字符串过长");
    }

    void string(SourceId at, Count length) {
        if (length > std::numeric_limits<Count>::max() / 4)
            throw Failure(ErrorCode::budget, at, "字符串过长");
        charge(at, 1 + length / 64, 4 * length);
        if (length > limits.string)
            throw Failure(ErrorCode::budget, at, "字符串过长");
    }
};
} // namespace vela3d
