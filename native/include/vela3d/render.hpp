#pragma once
#include "budget.hpp"
#include "types.hpp"

namespace vela3d {
class WorkerPool;
[[nodiscard]] Result render_scene(const Scene& scene, Budget& budget, WorkerPool* pool = nullptr);
}
