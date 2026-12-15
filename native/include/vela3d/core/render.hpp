#pragma once
#include "vela3d/core/budget.hpp"
#include "vela3d/core/types.hpp"

namespace vela3d::core {
[[nodiscard]] Result render_scene(Scene& scene, Budget& budget);
}
