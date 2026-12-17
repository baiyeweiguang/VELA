#include "vela3d/core/camera.hpp"
#include "vela3d/core/scene.hpp"
#include "vela3d/extend/model.hpp"

#include <pybind11/stl.h>

namespace py = pybind11;

PYBIND11_MODULE(_vela_native3d, m) {
    using namespace vela3d::core;
    m.attr("API_VERSION") = 8;
    // Keep the existing Python entry point for both camera.project and std:3d.
    m.def("model", [](py::object vm, Py_ssize_t at, std::string_view name,
                      py::list args) -> py::object {
        Context ctx{vm, at};
        try {
            if (name == "camera.project") return live_project(ctx, args);
            return vela3d::extend::model(ctx, name, args);
        } catch (const Failure &err) {
            Context{vm, static_cast<Py_ssize_t>(err.at)}.error(err.what(), "E_3D");
        }
    });
    m.def("direction", [](Py_ssize_t at, const Vec &value) {
        try {
            const Vec v = unit_direction(value, at);
            return py::make_tuple(v[0], v[1], v[2]);
        } catch (const Failure &e) {
            Context{py::none(), at}.error(e.what(), "E_3D");
        }
    });
    m.def("check_camera", [](Py_ssize_t at, const Vec &eye, const Vec &target, const Vec &up) {
        try {
            (void)camera_axes(Camera{eye, target, up, 0, 0, static_cast<SourceId>(at)});
        } catch (const Failure &e) {
            Context{py::none(), at}.error(e.what(), "E_3D");
        }
    });
    bind_mesh_cache(m);
    vela3d::extend::bind_curves(m);
    vela3d::extend::bind_vectors(m);
    bind_shadows(m);
    bind_pose(m);
    bind_assemblies(m);
    bind_panels(m);
    m.def("transform_value", [](py::object vm, Py_ssize_t at, py::object value) {
        Context ctx{vm, at};
        return transform_value(ctx, value);
    });
    m.def("compose", [](py::object vm, Py_ssize_t at, py::tuple parent, py::tuple local) {
        Context ctx{vm, at};
        return compose(ctx, parent, local);
    });
    m.def("geometry", [](py::object vm, Py_ssize_t at, std::string_view kind,
                         py::list values, py::dict attrs, py::tuple matrix) {
        Context ctx{vm, at};
        return geometry(ctx, kind, values, attrs, matrix);
    });
    m.def("oval_axes", [](py::object vm, Py_ssize_t at, py::list values, py::tuple matrix) {
        Context ctx{vm, at};
        return oval_axes(ctx, values, matrix);
    });
    m.def("painted_faces", [](py::object vm, Py_ssize_t at, py::object scene,
                              py::object shape, py::iterable indices) {
        Context ctx{vm, at};
        return painted_faces(ctx, scene, shape, indices);
    });
    bind_scene(m);
}
