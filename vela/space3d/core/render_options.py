"""Bind optional 3D rendering attributes to immutable native inputs."""

import re

from ...common.errors import VelaError
from .geometry import invalid, scalar, vector


def require_renderer(scene, at, feature):
    if scene.native is None:
        raise VelaError(
            at,
            f"{feature} 需要 C++ 三维后端，请安装 ./native 并使用 auto 或 cpp",
            "E_BACKEND",
        )


def _fields(value, allowed, at, name):
    if not isinstance(value, dict):
        raise invalid(at, f"{name} 需要对象")
    for key in value:
        if key not in allowed:
            raise invalid(at, f"{name} 不支持属性 {key}")


def _color(value, at):
    if not isinstance(value, str) or not re.fullmatch(
        r"#[a-fA-F0-9]{3}(?:[a-fA-F0-9]{3})?", value
    ):
        raise invalid(at, "光源和材质需要 #rgb 或 #rrggbb 颜色")
    return value


def _positive(value, at, key):
    value = scalar(value, at)
    if value < 0:
        raise invalid(at, f"{key} 不能为负数")
    return value


def lights(vm, scene, value, at):
    """Snapshot vectors before the next sample can mutate their arrays."""
    if not isinstance(value, list):
        raise invalid(at, "lights 需要光源数组")
    vm.charge(at, 1 + 6 * len(value), 384 * len(value))
    result = []
    for fields in value:
        kind = fields.get("type") if isinstance(fields, dict) else None
        if kind not in ("ambient", "directional", "point"):
            raise invalid(at, "光源 type 需要 ambient、directional 或 point")
        allowed = {"type", "color", "intensity"}
        if kind == "directional":
            allowed.add("direction")
        elif kind == "point":
            allowed.update(("position", "decay"))
        _fields(fields, allowed, at, "光源")
        lamp = {
            "type": kind,
            "color": _color(fields.get("color", "#fff"), at),
            "intensity": _positive(fields.get("intensity", 1.0), at, "intensity"),
        }
        if kind == "directional":
            d = vector(fields.get("direction"), at)
            scene.native.direction(at, d)
            lamp["direction"] = d
        if kind == "point":
            lamp["position"] = vector(fields.get("position"), at)
            lamp["decay"] = _positive(fields.get("decay", 0.0), at, "decay")
        result.append(lamp)
    return tuple(result)


def _material(value, at):
    if isinstance(value, str):
        return {"fill": _color(value, at)}
    _fields(value, ("fill", "specular", "shininess", "emissive"), at, "材质")
    result = {}
    for name, field in value.items():
        if name == "shininess":
            field = scalar(field, at)
            if field <= 0:
                raise invalid(at, "shininess 需要正数")
        elif name == "specular" and isinstance(field, float):
            if not 0 <= field <= 1:
                raise invalid(at, "高光强度 specular 需要在 0 到 1 之间")
        else:
            field = _color(field, at)
        result[name] = field
    return result


def _flag(value, at):
    if isinstance(value, bool):
        return value
    if value in ("true", "false"):
        return value == "true"
    raise invalid(at, "castShadow 和 receiveShadow 需要 true 或 false")


def _lines(vm, shape, attrs, mode, face_count):
    at = shape.at
    if mode == "wireframe":
        raise invalid(at, "轮廓或隐藏线需要 mode=solid 或 hidden")
    if "contours" in attrs:
        kinds = attrs.pop("contours")
        if isinstance(kinds, str):
            kinds = kinds.split()
        if (
            not isinstance(kinds, list)
            or not kinds
            or any(
                k not in ("silhouette", "border", "crease", "material") for k in kinds
            )
        ):
            raise invalid(
                at, "contours 需要 silhouette、border、crease、material 的组合"
            )
        shape.contours = tuple(dict.fromkeys(kinds))
        if "material" in kinds and shape.groups is None:
            # A changing light does not change the identity of a material.
            shape.groups = [0] * face_count
    if "creaseAngle" in attrs:
        shape.crease_angle = scalar(attrs.pop("creaseAngle"), at)
        if "crease" not in shape.contours or not 0 <= shape.crease_angle <= 180:
            raise invalid(at, "creaseAngle 需要 crease 轮廓和 0 到 180 度的阈值")
    if "hiddenStyle" in attrs:
        style = attrs.pop("hiddenStyle")
        _fields(
            style,
            (
                "stroke",
                "stroke-width",
                "stroke-dasharray",
                "stroke-dashoffset",
                "stroke-opacity",
                "stroke-linecap",
                "stroke-linejoin",
                "opacity",
                "class",
                "color",
                "vector-effect",
            ),
            at,
            "hiddenStyle",
        )
        shape.hidden_style = {}
        for key, value in style.items():
            if key == "stroke-dasharray" and isinstance(value, list):
                from ...svg.arrays import array_value

                value = array_value(vm, "mesh", key, value, at)
            shape.hidden_style[key] = vm.svg_value(value, at).value
    shape.style.setdefault("stroke", "currentColor")


def bind_options(vm, scene, shape, attrs, faces, textured, mode):
    """Groups index logical faces, even when UV mapping triangulates them later."""
    at = shape.at
    if shape.kind == "mesh" and "groups" in attrs:
        raw = attrs.pop("groups")
        if not isinstance(raw, list) or len(raw) != len(faces):
            raise invalid(at, "mesh groups 需要每个面一个非负整数索引")
        vm.charge(at, len(raw), 32 * len(raw))
        shape.groups = []
        for index in raw:
            if (
                not isinstance(index, float)
                or not index.is_integer()
                or not 0 <= index < 2**53
            ):
                raise invalid(at, "mesh groups 需要非负安全整数索引")
            shape.groups.append(int(index))
    if "material" in attrs or shape.kind == "mesh" and "materials" in attrs:
        require_renderer(scene, at, "三维材质")
        if not faces or mode != "solid" or shape.style.get("fill") == "none":
            raise invalid(at, "材质需要有填充的面")
        if "material" in attrs:
            materials = [attrs.pop("material")]
        else:
            materials = attrs.pop("materials")
        if not isinstance(materials, list) or not materials:
            raise invalid(at, "materials 需要非空材质数组")
        vm.charge(at, 4 * len(materials), 256 * len(materials))
        shape.materials = tuple(_material(m, at) for m in materials)
        if len(materials) > 1 and shape.groups is None:
            if len(materials) != len(faces):
                raise invalid(at, "materials 需要逐面指定材质，或用 groups 选择材质")
            shape.groups = list(range(len(faces)))
    if shape.kind == "mesh" and any(
        k in attrs for k in ("contours", "creaseAngle", "hiddenStyle")
    ):
        require_renderer(scene, at, "网格轮廓和隐藏线")
        _lines(vm, shape, attrs, mode, len(faces))
    if textured and shape.groups is not None:
        n = sum(len(face) - 2 for face in faces)
        vm.charge(at, n, 8 * n)
        shape.groups = [
            g for g, face in zip(shape.groups, faces) for _ in range(len(face) - 2)
        ]
    if "castShadow" in attrs or "receiveShadow" in attrs:
        require_renderer(scene, at, "平面阴影")
        shape.shadow = _flag(attrs.pop("castShadow", False), at)
        shape.receiver = _flag(attrs.pop("receiveShadow", False), at)
        if shape.shadow and (
            not faces
            or mode == "wireframe"
            or (shape.kind != "mesh" and shape.style.get("fill") == "none")
        ):
            raise invalid(at, "castShadow 需要遮挡面")
        if shape.receiver and (
            shape.kind not in ("rect", "polygon", "plane", "mesh")
            or len(faces) != 1
            or textured
            or mode != "solid"
            or shape.style.get("fill") == "none"
        ):
            raise invalid(at, "receiveShadow 需要单个有填充的平面")
