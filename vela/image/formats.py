"""Identify raster images and check their containers without decoding pixels."""

import re
from struct import unpack_from
from zlib import crc32

from ..common.errors import VelaError


_PNG_DEPTHS = {0: (1, 2, 4, 8, 16), 2: (8, 16), 3: (1, 2, 4, 8), 4: (8, 16), 6: (8, 16)}


def _png(data):
    view = memoryview(data)
    pos = 8
    palette = False
    pixel_bytes = previous = None
    while pos + 12 <= len(data):
        length, kind = unpack_from(">I4s", data, pos)
        start = pos + 8
        end = start + length
        if end + 4 > len(data) or crc32(view[pos + 4:end]) != unpack_from(">I", data, end)[0]:
            return
        if pos == 8:
            if kind != b"IHDR" or length != 13:
                return
            w, h, depth, color, compression, filters, interlace = unpack_from(">II5B", data, start)
            if depth not in _PNG_DEPTHS.get(color, ()) or compression or filters or interlace > 1:
                return
        elif kind == b"PLTE":
            if palette or pixel_bytes is not None or color in (0, 4) or not 0 < length <= 768 or length % 3:
                return
            palette = True
        elif kind == b"IDAT":
            if (color == 3 and not palette) or (pixel_bytes is not None and previous != kind):
                return
            pixel_bytes = (pixel_bytes or 0) + length
        elif kind == b"IEND":
            if pixel_bytes and not length and end + 4 == len(data):
                return w, h
            return
        elif not kind.isalpha() or not kind[0] & 32:  # Unknown critical chunk or repeated header.
            return
        previous = kind
        pos = end + 4


# Within entropy-coded scans, FF 00 escapes FF and restart markers are in-band.
_JPEG_MARKER = re.compile(rb"\xff(?![\x00\xd0-\xd7])")


def _jpeg(data):
    pos = 2
    dimensions = None
    scanned = False
    while pos + 1 < len(data) and data[pos] == 0xFF:
        while pos + 1 < len(data) and data[pos + 1] == 0xFF:
            pos += 1
        if pos + 1 >= len(data):
            return
        marker = data[pos + 1]
        pos += 2
        if marker == 0xD9:
            if scanned and pos == len(data):
                return dimensions
            return
        if marker < 0xC0 or 0xD0 <= marker <= 0xD8 or pos + 2 > len(data):
            return
        length = unpack_from(">H", data, pos)[0]
        end = pos + length
        if length < 2 or end > len(data):
            return
        if 0xC0 <= marker <= 0xCF and marker not in (0xC4, 0xC8, 0xCC):
            if dimensions or length < 11 or length != 8 + 3 * data[pos + 7]:
                return
            h, w = unpack_from(">HH", data, pos + 3)
            dimensions = w, h
        if marker == 0xDA:  # Start of scan. Progressive JPEG can have several.
            if not dimensions or length < 8 or length != 6 + 2 * data[pos + 2]:
                return
            following = _JPEG_MARKER.search(data, end)
            if following is None or following.start() == end:
                return
            scanned = True
            end = following.start()
        pos = end


def _pair(data, offset):
    # A WebP canvas or frame stores each coordinate in three little-endian bytes.
    x = int.from_bytes(data[offset:offset + 3], "little")
    y = int.from_bytes(data[offset + 3:offset + 6], "little")
    return x, y


def _webp(data, pos, limit, frame=False):
    canvas = dimensions = None
    animated = animation_header = False
    while pos + 8 <= limit:
        kind, length = unpack_from("<4sI", data, pos)
        start = pos + 8
        end = start + length
        if end + length % 2 > limit:
            return
        if kind == b"VP8X":
            if frame or pos != 12 or length != 10:
                return
            w, h = _pair(data, start + 4)
            canvas = w + 1, h + 1
            animated = bool(data[start] & 2)
        elif kind == b"ANIM":
            if not animated or length != 6:
                return
            animation_header = True
        elif kind == b"ANMF":
            if not animation_header or length < 16:
                return
            x, y = _pair(data, start)
            w, h = _pair(data, start + 6)
            if (2 * x + w >= canvas[0] or 2 * y + h >= canvas[1]
                    or _webp(data, start + 16, end, frame=True) != (w + 1, h + 1)):
                return
            dimensions = canvas
        elif kind in (b"VP8 ", b"VP8L"):
            if animated or dimensions:
                return
            if kind == b"VP8 ":
                if length <= 10 or data[start] & 1 or data[start + 3:start + 6] != b"\x9d\x01\x2a":
                    return
                w, h = unpack_from("<HH", data, start + 6)
                dimensions = w & 0x3FFF, h & 0x3FFF
            else:
                if length <= 5 or data[start] != 0x2F or data[start + 4] & 0xE0:
                    return
                bits = unpack_from("<I", data, start + 1)[0]
                dimensions = (bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1
        pos = end + length % 2
    if pos == limit and (not canvas or canvas == dimensions):
        return dimensions


def identify(data, at):
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        kind, dimensions = "png", _png(data)
    elif data.startswith(b"\xff\xd8"):
        kind, dimensions = "jpeg", _jpeg(data)
    elif (data.startswith(b"RIFF") and data[8:12] == b"WEBP"
          and unpack_from("<I", data, 4)[0] == len(data) - 8):
        kind, dimensions = "webp", _webp(data, 12, len(data))
    else:
        raise VelaError(at, "Expected a PNG, JPEG or WebP image", "E_IMAGE_FORMAT")
    if not dimensions or not all(dimensions):
        raise VelaError(at, f"Invalid or truncated {kind.upper()} image", "E_IMAGE_FORMAT")
    w, h = dimensions
    if w * h > 100_000_000:
        raise VelaError(at, "Image exceeds 100,000,000 pixels", "E_IMAGE_FORMAT")
    return kind, w, h
