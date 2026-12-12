"""Primitive operations for the VELA numeric and string subset."""

import math
import re
from decimal import ROUND_HALF_UP, Decimal, localcontext

UNDEFINED = object()
UNSET = object()
NAN = float("nan")
INF = float("inf")
DECIMAL = re.compile(r"[+-]?(?:Infinity|(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)", re.ASCII)


def truth(v):
    if v is UNDEFINED or v is None:
        return False
    if isinstance(v, float):
        return bool(v) and not math.isnan(v)
    if isinstance(v, (str, bool)):
        return bool(v)
    return True


def equal(x, y):
    if type(x) is not type(y):
        return False
    return x == y if isinstance(x, (float, str, bool)) else x is y


def number(v):
    if v is UNDEFINED:
        return NAN
    if v is None:
        return 0.0
    if isinstance(v, (float, bool)):
        return float(v)
    if isinstance(v, str):
        s = v.strip().strip("\ufeff").strip()
        if not s:
            return 0.0
        if DECIMAL.fullmatch(s):
            return float(s)
        if re.fullmatch("0(?:[xX][a-fA-F0-9]+|[bB][01]+|[oO][0-7]+)", s):
            try:
                return float(int(s, 0))
            except OverflowError:
                return INF
    return NAN


def decimal(x):
    if not math.isfinite(x):
        return "NaN" if math.isnan(x) else ("-" if x < 0 else "") + "Infinity"
    if not x:
        return "0"
    s = repr(x)
    if "e" in s:
        if 1e-6 <= abs(x) < 1e21:
            return format(Decimal(s), "f")
        base, exp = s.split("e")
        return f"{base}e{int(exp):+}"
    return s.removesuffix(".0")


def fixed(x, digits):
    if not math.isfinite(x) or abs(x) >= 1e21:
        return decimal(x)
    with localcontext() as ctx:
        ctx.prec = 128
        ctx.rounding = ROUND_HALF_UP
        return format(Decimal.from_float(x if x else 0.0), f".{digits}f")


def utf16(s):
    return s.encode("utf-16-be", "surrogatepass")


def normalize(s):
    return utf16(s).decode("utf-16-be", "surrogatepass") if not s.isascii() else s


def negative(x):
    return math.copysign(1.0, x) < 0


def power(x, y):
    if y == 0:
        return 1.0
    if math.isnan(x) or math.isnan(y) or abs(x) == 1 and math.isinf(y):
        return NAN
    if x == 0 and y < 0:
        return -INF if negative(x) and y % 2 == 1 else INF
    try:
        return math.pow(x, y)
    except ValueError:
        return NAN
    except OverflowError:
        return -INF if x < 0 and y % 2 == 1 else INF


def arithmetic(op, x, y):
    if op == "+":
        return x + y
    if op == "-":
        return x - y
    if op == "*":
        return x * y
    if op == "/":
        if y == 0:
            if not x or math.isnan(x):
                return NAN
            return -INF if negative(x) != negative(y) else INF
        return x / y
    if op == "%":
        return math.fmod(x, y) if y and not math.isinf(x) else NAN
    return power(x, y)


MATH = {
    "abs",
    "max",
    "min",
    "floor",
    "ceil",
    "round",
    "trunc",
    "sqrt",
    "pow",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "atan2",
}


def math_call(name, args):
    x = args[0] if args else NAN
    y = args[1] if len(args) > 1 else NAN
    if name == "pow":
        return power(x, y)
    if name in ("min", "max"):
        if any(math.isnan(n) for n in args):
            return NAN
        select = min if name == "min" else max
        return select(args, key=lambda n: (n, not negative(n)), default=INF if name == "min" else -INF)
    if name == "abs":
        return abs(x)
    if name in ("round", "ceil", "floor", "trunc"):
        if not math.isfinite(x) or not x or abs(x) >= 2**52:
            return x
        if name == "round":
            result = math.floor(x) + int(x - math.floor(x) >= 0.5)
        else:
            result = getattr(math, name)(x)
        return math.copysign(float(result), x)
    try:
        return math.atan2(x, y) if name == "atan2" else getattr(math, name)(x)
    except ValueError:
        return NAN
