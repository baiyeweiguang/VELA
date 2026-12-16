#pragma once

#include <string_view>

namespace vela3d::extend {
// Account for a returned array before the builtin's arithmetic, in exactly
// the same order in the model adapter and in the fast VM dispatch.
template<class Capacity, class Charge>
void vector_cost(std::string_view name, Capacity capacity, Charge charge) {
    if (name != "dot") capacity(3);
    charge(name == "dot" ? 6 : name == "normalize" ? 8 : 9, 192);
}
} // namespace vela3d::extend
