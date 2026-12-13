#pragma once
#include "budget.hpp"
#include "types.hpp"

namespace vela3d {
[[nodiscard]] Result render_scene(Scene& scene, Budget& budget);
}
