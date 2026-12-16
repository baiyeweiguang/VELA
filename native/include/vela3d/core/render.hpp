#pragma once
#include "vela3d/core/budget.hpp"
#include "vela3d/core/types.hpp"

namespace vela3d::core {
class WorkerPool;
[[nodiscard]] Result render_scene(const Scene& scene, Budget& budget, WorkerPool* pool = nullptr);
}
