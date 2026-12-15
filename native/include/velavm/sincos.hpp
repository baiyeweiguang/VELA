#pragma once

#include <utility>

namespace velavm {
// Shared, reproducible radians implementation for Math and geometry.
std::pair<double, double> sincos_pair(double angle);
}
