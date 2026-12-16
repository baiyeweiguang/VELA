cmake_minimum_required(VERSION 3.18)
project(vela_native LANGUAGES CXX)

find_package(Python 3.10 REQUIRED COMPONENTS Interpreter Development.Module)
find_package(pybind11 CONFIG REQUIRED)
find_package(Threads REQUIRED)

# Compile the shared numeric implementation once. Each extension can still
# be imported independently, without a fourth shared library in the wheel.
add_library(vela_common OBJECT src/common/sincos.cpp)
target_include_directories(vela_common PUBLIC include)
target_link_libraries(vela_common PRIVATE pybind11::module)

pybind11_add_module(_vela_nativevm MODULE NO_EXTRAS
    src/velavm/bindings.cpp
    src/velavm/machine.cpp
    src/velavm/call.cpp
    src/velavm/expr.cpp
    src/velavm/flow.cpp
    src/velavm/values.cpp
)

pybind11_add_module(_vela_nativeaudio MODULE NO_EXTRAS
    src/velaaudio/bindings.cpp
    src/velaaudio/extend/graph.cpp
    src/velaaudio/extend/fft.cpp
)
target_include_directories(_vela_nativeaudio PRIVATE third_party)

# The scene renderer stays independent of Python and the modeling library.
add_library(vela3d_core STATIC
    src/vela3d/core/geometry.cpp
    src/vela3d/core/visibility.cpp
    src/vela3d/core/conics.cpp
    src/vela3d/core/paths.cpp
    src/vela3d/core/render.cpp
)
target_include_directories(vela3d_core PUBLIC include)
target_link_libraries(vela3d_core PUBLIC Threads::Threads)
target_compile_features(vela3d_core PUBLIC cxx_std_20)
target_link_libraries(_vela_nativevm PRIVATE vela3d_core)
# Match the host's Python sum() accumulation when testing tiny polygon areas.
if(Python_VERSION VERSION_LESS "3.12")
    target_compile_definitions(vela3d_core PRIVATE VELA_PY_LEGACY_SUM=1)
endif()

pybind11_add_module(_vela_native3d MODULE NO_EXTRAS
    src/vela3d/bindings.cpp
    src/vela3d/core/assemblies.cpp
    src/vela3d/core/camera.cpp
    src/vela3d/core/context.cpp
    src/vela3d/core/faces.cpp
    src/vela3d/core/mesh.cpp
    src/vela3d/core/panels.cpp
    src/vela3d/core/pose.cpp
    src/vela3d/core/scene.cpp
    src/vela3d/core/shadows.cpp
    src/vela3d/core/transform.cpp
    src/vela3d/extend/curves.cpp
    src/vela3d/extend/extrude.cpp
    src/vela3d/extend/model.cpp
    src/vela3d/extend/operations.cpp
    src/vela3d/extend/queries.cpp
    src/vela3d/extend/solids.cpp
    src/vela3d/extend/surfaces.cpp
    src/vela3d/extend/uv.cpp
    src/vela3d/extend/vectors.cpp
)
target_link_libraries(_vela_native3d PRIVATE vela3d_core)
target_compile_definitions(_vela_native3d PRIVATE
    VELA3D_CONFIG="$<CONFIG>"
    VELA3D_COMPILER="${CMAKE_CXX_COMPILER_ID} ${CMAKE_CXX_COMPILER_VERSION}"
)

if(NOT SKBUILD_PROJECT_VERSION)
    set(SKBUILD_PROJECT_VERSION "dev")
endif()
set(native_modules _vela_nativevm _vela_nativeaudio _vela_native3d)
foreach(target IN LISTS native_modules)
    target_link_libraries(${target} PRIVATE vela_common)
    target_compile_definitions(${target} PRIVATE VELA_NATIVE_VERSION="${SKBUILD_PROJECT_VERSION}")
endforeach()

set(native_targets vela_common vela3d_core ${native_modules})
set_target_properties(${native_targets} PROPERTIES
    CXX_STANDARD 20
    CXX_STANDARD_REQUIRED ON
    CXX_EXTENSIONS OFF
    POSITION_INDEPENDENT_CODE ON
    CXX_VISIBILITY_PRESET hidden
    VISIBILITY_INLINES_HIDDEN ON
)
# Preserve binary64 evaluation order, including separate products and sums.
if(MSVC)
    set(fp_options /fp:strict)
elseif(CMAKE_CXX_COMPILER_ID MATCHES "^(GNU|Clang|AppleClang)$")
    set(fp_options -fno-fast-math -ffp-contract=off)
endif()
foreach(target IN LISTS native_targets)
    target_compile_options(${target} PRIVATE ${fp_options})
    if(MSVC)
        target_compile_options(${target} PRIVATE /utf-8 /Zc:__cplusplus /bigobj)
        target_compile_definitions(${target} PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
    endif()
endforeach()

# Report the selected configuration's optimizer switches, not machine paths.
set(optimizer "")
foreach(config IN ITEMS Release Debug RelWithDebInfo MinSizeRel)
    string(TOUPPER "${config}" upper)
    separate_arguments(flags NATIVE_COMMAND "${CMAKE_CXX_FLAGS} ${CMAKE_CXX_FLAGS_${upper}}")
    list(FILTER flags INCLUDE REGEX "^[-/]O[A-Za-z0-9]*$")
    list(JOIN flags " " opts)
    string(APPEND optimizer "$<$<CONFIG:${config}>:${opts}>")
endforeach()
list(JOIN fp_options " " floating_point)
target_compile_definitions(_vela_native3d PRIVATE VELA3D_FLAGS="${optimizer} ${floating_point}")

install(TARGETS ${native_modules} LIBRARY DESTINATION . RUNTIME DESTINATION .)
