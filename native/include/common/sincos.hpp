#pragma once

#include <utility>

namespace vela::common {
// Match vela.common.rotation for the VM, geometry and audio. Callers without the GIL
// must ensure |angle| < 2^24 and FE_TONEAREST to avoid the Python fallback.
std::pair<double, double> sincos_pair(double angle);
}  // namespace vela::common
