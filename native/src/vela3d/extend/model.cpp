#include "vela3d/extend/model.hpp"

namespace vela3d::extend {

py::object model(Context &ctx, std::string_view name, py::list args) {
    if (name == "bezier" || name == "catmullRom") return curves(ctx, name, args);
    if (name == "transform" || name == "join" || name == "raycast" || name == "faceNormal")
        return operations(ctx, name, args);
    if (name == "uv") return uv(ctx, args);
    if (name == "extrude") return extrude(ctx, args);
    if (name == "sweep" || name == "surface" || name == "loft")
        return surfaces(ctx, name, args);
    if (name == "project" || name == "bounds" ||
        name == "dot" || name == "cross" || name == "normalize")
        return queries(ctx, name, args);
    return solids(ctx, name, args);
}

}  // namespace vela3d::extend
