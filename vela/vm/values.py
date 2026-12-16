"""Primitive operations for the VELA numeric and string subset."""

import math
import re
from decimal import ROUND_HALF_UP, Decimal, localcontext

from ..common.rotation import sincos

UNDEFINED = object()
UNSET = object()
NAN = float("nan")
INF = float("inf")
DIGITS = "0123456789abcdefghijklmnopqrstuvwxyz"
DECIMAL = re.compile(r"[+-]?(?:Infinity|(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)", re.ASCII)
WHITESPACE = "\t\n\v\f\r \xa0\u1680\u2028\u2029\u202f\u205f\u3000\ufeff" + "".join(
    chr(i) for i in range(0x2000, 0x200B)
)


def splitmix64(position, seed):
    """One position of VELA's reproducible random stream, mapped to [0, 1)."""
    mask = (1 << 64) - 1
    z = (seed + position * 0x9E3779B97F4A7C15) & mask
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & mask
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & mask
    return ((z ^ (z >> 31)) >> 11) / (1 << 53)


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
        s = v.strip(WHITESPACE)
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


def uint32(x):
    return int(x) & 0xFFFFFFFF if math.isfinite(x) else 0


def int32(x):
    return ((uint32(x) + 0x80000000) & 0xFFFFFFFF) - 0x80000000


def parse_float(text):
    prefix = DECIMAL.match(text.lstrip(WHITESPACE))
    return float(prefix[0]) if prefix else NAN


def parse_int(text, radix):
    base = int32(radix)
    if base and not 2 <= base <= 36:
        return NAN
    s = text.lstrip(WHITESPACE)
    negative_sign = s.startswith("-")
    if s.startswith(("+", "-")):
        s = s[1:]
    if base in (0, 16) and s.startswith(("0x", "0X")):
        base, s = 16, s[2:]
    base = base or 10
    value = 0
    for i, char in enumerate(s):
        digit = DIGITS.find(char.lower()) if char.isascii() else -1
        if not 0 <= digit < base:
            if i == 0:
                return NAN
            break
        value = value * base + digit
        if value.bit_length() > 1024:
            return -INF if negative_sign else INF
    if not s:
        return NAN
    try:
        result = float(value)
    except OverflowError:
        result = INF
    return -result if negative_sign else result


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


def radix_string(x: float, radix: int) -> str:
    """Format a binary64 number for Number.toString with a validated radix."""
    if radix == 10 or not x or not math.isfinite(x):
        return decimal(x)

    fraction, whole = math.modf(abs(x))
    # Track half a unit in the last place as each fractional digit is emitted.
    # The smallest subnormal is the minimum nonzero tolerance in binary64.
    tolerance = max(math.ulp(x) / 2, math.ulp(0.0))
    tail = []
    while fraction >= tolerance:
        fraction, digit = math.modf(fraction * radix)
        tail.append(int(digit))
        tolerance *= radix
        if fraction + tolerance > 1 and (fraction > 0.5 or fraction == 0.5 and tail[-1] % 2):
            # Carry through trailing maximal digits, possibly into the integer.
            while tail and tail[-1] == radix - 1:
                tail.pop()
            if tail:
                tail[-1] += 1
            else:
                whole += 1
            break

    # Beyond binary64's integer precision, low-order digits are zero-filled.
    digits = []
    while whole / radix >= 2**53:
        whole /= radix
        digits.append("0")
    while whole:
        remainder = whole % radix
        digits.append(DIGITS[int(remainder)])
        whole = (whole - remainder) / radix
    result = "".join(reversed(digits)) or "0"
    if tail:
        result += "." + "".join(DIGITS[digit] for digit in tail)
    return ("-" if x < 0 else "") + result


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
    if op == "**":
        return power(x, y)
    a, b = int32(x), int32(y)
    if op == "&":
        return float(a & b)
    if op == "|":
        return float(a | b)
    if op == "^":
        return float(a ^ b)
    if op == "<<":
        return float(int32(a << (b & 31)))
    if op == ">>":
        return float(a >> (b & 31))
    if op == ">>>":
        return float(uint32(x) >> (b & 31))
    raise ValueError(op)


MATH_CONSTANTS = {
    "PI": math.pi,
    "E": math.e,
    "SQRT2": math.sqrt(2),
    "SQRT1_2": math.sqrt(0.5),
}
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
    "hypot",
    "log",
    "exp",
    "imul",
    "sign",
    "cbrt",
    "log2",
    "log10",
    "sinh",
    "cosh",
    "tanh",
}


def math_call(name, args):
    x = args[0] if args else NAN
    y = args[1] if len(args) > 1 else NAN
    if name == "pow":
        return power(x, y)
    if name == "imul":
        # Retain the low 32 bits before conversion back to binary64.
        return float(int32(int32(x) * int32(y)))
    if name == "sign":
        return x if math.isnan(x) or not x else math.copysign(1.0, x)
    if name == "cbrt":
        if not x or not math.isfinite(x):
            return x
        # Scale the mantissa first, including on Python 3.10 without math.cbrt.
        mantissa, exponent = math.frexp(abs(x))
        power_of_two, remainder = divmod(exponent, 3)
        root = (mantissa * (1 << remainder)) ** (1 / 3)
        return math.copysign(math.ldexp(root, power_of_two), x)
    if name == "sin":
        return sincos(x)[0]
    if name == "cos":
        return sincos(x)[1]
    if name == "hypot":
        return math.hypot(*args)
    if name in ("log", "log2", "log10") and x == 0:
        return -INF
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
    except OverflowError:
        return math.copysign(INF, x) if name == "sinh" else INF
