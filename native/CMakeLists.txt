cmake_minimum_required(VERSION 3.18)
project(vela_native3d LANGUAGES CXX)

find_package(Python 3.10 REQUIRED COMPONENTS Interpreter Development.Module)
find_package(pybind11 CONFIG REQUIRED)

add_library(vela3d_core STATIC
    src/geometry.cpp
    src/visibility.cpp
    src/conics.cpp
    src/paths.cpp
    src/render.cpp
)
target_include_directories(vela3d_core PUBLIC include)
target_compile_features(vela3d_core PUBLIC cxx_std_20)
set_target_properties(vela3d_core PROPERTIES
    POSITION_INDEPENDENT_CODE ON
    CXX_VISIBILITY_PRESET hidden
    VISIBILITY_INLINES_HIDDEN ON
)

# Match the host's Python sum() accumulation when testing tiny polygon areas.
if(Python_VERSION VERSION_LESS "3.12")
    target_compile_definitions(vela3d_core PRIVATE VELA_PY_LEGACY_SUM=1)
endif()

pybind11_add_module(_vela_nativevm MODULE NO_EXTRAS
    src/vm.cpp
    src/vm_sincos.cpp
    src/vm_expr.cpp
    src/vm_values.cpp
    src/vm_flow.cpp
    src/vm_call.cpp
)
target_include_directories(_vela_nativevm PRIVATE include)
pybind11_add_module(_vela_nativeaudio MODULE NO_EXTRAS src/audio.cpp src/audio_fft.cpp src/vm_sincos.cpp)
target_include_directories(_vela_nativeaudio PRIVATE include third_party)

pybind11_add_module(_vela_native3d MODULE NO_EXTRAS
    src/bindings.cpp
    src/model/assemblies.cpp
    src/model/curves.cpp
    src/model/extrude.cpp
    src/model/faces.cpp
    src/model/mesh.cpp
    src/model/model.cpp
    src/model/operations.cpp
    src/model/panels.cpp
    src/model/pose.cpp
    src/model/queries.cpp
    src/model/shadows.cpp
    src/model/solids.cpp
    src/model/surfaces.cpp
    src/model/transform.cpp
    src/model/uv.cpp
    src/vm_sincos.cpp
)
target_link_libraries(_vela_native3d PRIVATE vela3d_core)
target_compile_features(_vela_native3d PRIVATE cxx_std_20)
if(NOT SKBUILD_PROJECT_VERSION)
    set(SKBUILD_PROJECT_VERSION "dev")
endif()
target_compile_definitions(_vela_native3d PRIVATE
    VELA3D_VERSION="${SKBUILD_PROJECT_VERSION}"
    VELA3D_CONFIG="$<CONFIG>"
    VELA3D_COMPILER="${CMAKE_CXX_COMPILER_ID} ${CMAKE_CXX_COMPILER_VERSION}"
)

set_target_properties(vela3d_core _vela_native3d _vela_nativevm _vela_nativeaudio PROPERTIES
    CXX_STANDARD 20
    CXX_STANDARD_REQUIRED ON
    CXX_EXTENSIONS OFF
)
# Preserve binary64 evaluation order, including separate products and sums.
if(MSVC)
    set(fp_options /fp:strict)
elseif(CMAKE_CXX_COMPILER_ID MATCHES "^(GNU|Clang|AppleClang)$")
    set(fp_options -fno-fast-math -ffp-contract=off)
endif()
foreach(target IN ITEMS vela3d_core _vela_native3d _vela_nativevm _vela_nativeaudio)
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

target_compile_definitions(_vela_nativevm PRIVATE VELA3D_VERSION="${SKBUILD_PROJECT_VERSION}")

install(TARGETS _vela_native3d _vela_nativevm _vela_nativeaudio LIBRARY DESTINATION . RUNTIME DESTINATION .)
