#pragma once

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <exception>
#include <functional>
#include <mutex>
#include <stdexcept>
#include <system_error>
#include <thread>
#include <utility>
#include <vector>

namespace vela3d::core {

// Owned by a compilation, reused across scenes and refinement rounds. Jobs
// use only native data. The submitting thread alone may poll the interpreter.
class WorkerPool {
    using Job = std::function<void(std::size_t, std::size_t, const std::atomic_bool&)>;
    std::mutex mutex_;
    std::condition_variable ready_, finished_;
    std::vector<std::thread> threads_;
    std::size_t generation_ = 0, pending_ = 0, count_ = 0;
    std::atomic_size_t next_{0};
    std::atomic_bool stop_{false};
    bool closing_ = false;
    Job job_;
    std::exception_ptr failure_;

    void worker(std::size_t id) {
        std::unique_lock lock(mutex_);
        std::size_t seen = 0;
        for (;;) {
            ready_.wait(lock, [&] { return closing_ || seen != generation_; });
            if (closing_) return;
            seen = generation_;
            lock.unlock();
            try {
                while (!stop_.load(std::memory_order_relaxed)) {
                    const auto i = next_.fetch_add(1, std::memory_order_relaxed);
                    if (i >= count_) break;
                    job_(id, i, stop_);
                }
            } catch (...) {
                stop_ = true;
                lock.lock();
                if (!failure_) failure_ = std::current_exception();
                lock.unlock();
            }
            lock.lock();
            if (!--pending_) finished_.notify_one();
        }
    }

public:
    const std::size_t width;

    explicit WorkerPool(std::size_t n) : width(n) {
        if (!n || n > 64) throw std::invalid_argument("invalid worker count");
    }

    ~WorkerPool() {
        {
            std::lock_guard lock(mutex_);
            closing_ = true;
        }
        ready_.notify_all();
        for (auto& t : threads_) t.join();
    }

    // A batch is a lifetime boundary. Even on interruption, drain all workers
    // before the caller destroys the scene or any captured stack variables.
    bool run(std::size_t count, Job job, const std::function<void()>& poll) {
        std::unique_lock lock(mutex_);
        if (job_) return false;  // concurrent callers can safely run serially
        if (threads_.empty()) {
            threads_.reserve(width);
            try {
                for (std::size_t i = 0; i < width; ++i)
                    threads_.emplace_back([this, i] { worker(i); });
            } catch (const std::system_error&) {
                if (threads_.empty()) return false;
            }
        }
        job_ = std::move(job);
        count_ = count;
        pending_ = threads_.size();
        next_ = 0;
        stop_ = false;
        failure_ = nullptr;
        ++generation_;
        ready_.notify_all();
        std::exception_ptr interrupted;
        while (pending_) {
            if (finished_.wait_for(lock, std::chrono::milliseconds(20)) == std::cv_status::timeout
                    && !interrupted) {
                lock.unlock();
                try {
                    poll();
                } catch (...) {
                    interrupted = std::current_exception();
                    stop_ = true;
                }
                lock.lock();
            }
        }
        job_ = {};
        if (interrupted) std::rethrow_exception(interrupted);
        if (failure_) std::rethrow_exception(failure_);
        return true;
    }
};
} // namespace vela3d::core
