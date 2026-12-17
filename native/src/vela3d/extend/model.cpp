#include "vela3d/extend/model.hpp"

namespace vela3d::extend {

py::object model(Context &ctx, std::string_view name, py::list args) {
    if (name == "bezier" || name == "catmullRom") return curves(ctx, name, args);
    if (name == "extrude") return extrude(ctx, args);
    if (name == "sweep" || name == "surface" || name == "loft")
        return surfaces(ctx, name, args);
    if (name == "project" || name == "dot" || name == "cross" || name == "normalize")
        return queries(ctx, name, args);
    if (name == "box" || name == "sphere" || name == "cylinder" || name == "cone" ||
        name == "torus" || name == "icosahedron" || name == "lathe")
        return solids(ctx, name, args);
    ctx.error("Unknown std:3d function " + std::string(name));
}

}  // namespace vela3d::extend
