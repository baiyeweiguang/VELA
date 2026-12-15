"""Column-major homogeneous matrices and SVG transform lists."""

import math
from dataclasses import dataclass

from ..common.errors import VelaError
from ..common.rotation import sincos
from ..vm.values import decimal
from .checks import transform_commands
from .model import Attribute


class MatrixError(ValueError):
    """An invalid geometry operation, before its source location is known."""


def _finite(value):
    if type(value) in (float, int):
        try:
            value = float(value)
        except OverflowError:
            pass
        else:
            if math.isfinite(value):
                return value
    raise MatrixError("矩阵运算需要有限数值")


def _rotation(degrees):
    # Preserve exact quarter turns and the phase of very large angles.
    degrees = math.remainder(degrees, 360)
    quarter = round(degrees / 90)
    s, c = sincos(math.radians(degrees - quarter * 90))
    return ((s, c), (c, -s), (-s, -c), (-c, s))[quarter % 4]


@dataclass(frozen=True, slots=True)
class Matrix:
    # Keep the full last row even in 2D: transposing a translation needs it.
    values: tuple[float, ...] = (1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0)

    def __post_init__(self):
        if len(self.values) not in (9, 16):
            raise MatrixError("矩阵应为 3×3 或 4×4")
        object.__setattr__(self, "values", tuple(map(_finite, self.values)))

    @classmethod
    def from_array(cls, values):
        if len(values) == 6:
            a, b, c, d, e, f = values
            return cls((a, b, 0, c, d, 0, e, f, 1))
        if len(values) == 16:
            return cls(tuple(values))
        raise MatrixError("matrix 需要含 6 或 16 个数值的数组")

    @property
    def order(self):
        return 3 if len(self.values) == 9 else 4

    def affine2d(self):
        if self.order != 3 or self.values[2::3] != (0, 0, 1):
            raise MatrixError("二维变换需要二维仿射矩阵")
        a, b, _, c, d, _, e, f, _ = self.values
        return a, b, c, d, e, f

    def svg(self):
        return "matrix(" + " ".join(map(decimal, self.affine2d())) + ")"

    def _column(self, coords):
        # Keep the same addition order on Python 3.10+ (sum changed in 3.12).
        m = self.values
        if self.order == 3:
            x, y, w = coords
            return tuple(_finite(m[r] * x + m[r + 3] * y + m[r + 6] * w) for r in range(3))
        x, y, z, w = coords
        return tuple(
            _finite(m[r] * x + m[r + 4] * y + m[r + 8] * z + m[r + 12] * w) for r in range(4)
        )

    def __mul__(self, other):
        n = self.order
        if isinstance(other, Matrix):
            if other.order != n:
                raise MatrixError("矩阵相乘需要相同维度")
            return Matrix(
                tuple(x for i in range(0, n * n, n) for x in self._column(other.values[i : i + n]))
            )
        if not isinstance(other, list) or len(other) not in (n - 1, n):
            raise MatrixError(f"矩阵右侧需要同维矩阵或长度为 {n - 1} 或 {n} 的向量")
        coords = tuple(map(_finite, other))
        if len(coords) == n:
            return list(self._column(coords))
        *point, w = self._column((*coords, 1.0))
        if not w:
            raise MatrixError("变换后的点位于无穷远处，请显式传入齐次分量 w")
        return [_finite(v / w) for v in point]

    def transpose(self):
        n = self.order
        return Matrix(tuple(x for r in range(n) for x in self.values[r::n]))

    def inverse(self):
        # Fraction-free Gauss-Jordan elimination on [M | I]. Scaling each row
        # by its largest binary denominator makes every division exact. This
        # distinguishes truly singular matrices from invertible tiny scales.
        n = self.order
        rows = []
        for i in range(n):
            ratios = [x.as_integer_ratio() for x in self.values[i::n]]
            scale = max(d for _, d in ratios)
            row = [num * (scale // d) for num, d in ratios]
            rows.append(row + [scale if i == j else 0 for j in range(n)])
        previous = 1
        for i in range(n):
            k = next((k for k in range(i, n) if rows[k][i]), None)
            if k is None:
                raise MatrixError("矩阵不可逆")
            rows[i], rows[k] = rows[k], rows[i]
            pivot = rows[i][i]
            for j, row in enumerate(rows):
                if j != i:
                    rows[j] = [(v * pivot - row[i] * u) // previous for v, u in zip(row, rows[i])]
            previous = pivot
        try:
            return Matrix(tuple(rows[r][n + c] / previous for c in range(n) for r in range(n)))
        except OverflowError:
            raise MatrixError("逆矩阵超出有限数值范围") from None


def svg_transform_list(text):
    """Yield validated commands with their original angles and rotation centers."""
    if not isinstance(text, str):
        raise MatrixError("transform 需要字符串")
    try:
        yield from transform_commands(text, Attribute("transform", text, 0))
    except VelaError as exc:
        raise MatrixError(str(exc)) from None


def _components(name, args):
    if name == "matrix":
        return args
    if name == "translate":
        return (1, 0, 0, 1, args[0], args[1] if len(args) == 2 else 0)
    if name == "scale":
        return (args[0], 0, 0, args[-1], 0, 0)
    if name == "rotate":
        s, c = _rotation(args[0])
        x, y = args[1:] if len(args) == 3 else (0, 0)
        return (c, s, -s, c, x - c * x + s * y, y - s * x - c * y)
    s, c = sincos(math.radians(args[0]))
    if name == "skewX":
        return (1, 0, s / c, 1, 0, 0)
    if name == "skewY":
        return (1, s / c, 0, 1, 0, 0)
    raise MatrixError(f"不支持的变换 {name}")


def compose_transforms(transforms):
    """Compose validated SVG transform commands in source order."""
    m = Matrix()
    for name, args in transforms:
        m = m * Matrix.from_array(_components(name, args))
    return m


def parse_svg_transform(text: str) -> Matrix:
    return compose_transforms(svg_transform_list(text))


def matrix2d(value):
    if isinstance(value, str):
        return parse_svg_transform(value)
    if isinstance(value, list) and len(value) == 6:
        return Matrix.from_array(value)
    if isinstance(value, Matrix):
        value.affine2d()
        return value
    raise MatrixError("二维变换需要 SVG 变换字符串、六元数组或二维仿射矩阵")
