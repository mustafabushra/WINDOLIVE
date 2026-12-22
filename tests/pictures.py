"""Pictures for the tests: plain screens as JPEG, and a reader for our PNGs."""

import struct
import zlib

import numpy as np

from windolive.picture import Picture

COLORS = {
    "black": (0, 0, 0),
    "gray": (128, 128, 128),
    "silver": (192, 192, 192),
    "white": (255, 255, 255),
    "red": (255, 0, 0),
    "blue": (0, 0, 255),
}


def plain(size, color=(0, 0, 0)) -> Picture:
    """One color all over, by name or as (red, green, blue)."""
    return Picture.new(size, COLORS[color] if isinstance(color, str) else color)


def jpeg(size, color=(0, 0, 0), quality=75) -> bytes:
    return plain(size, color).jpeg(quality)


def paint(picture: Picture, box, color) -> None:
    """Fill x0, y0, x1, y1; the right and bottom edges are outside."""
    x0, y0, x1, y1 = box
    picture.pixels[y0:y1, x0:x1] = COLORS[color] if isinstance(color, str) else color


def read_png(data: bytes) -> np.ndarray:
    """The pixels of an 8-bit PNG that uses filters 0 (none), 1 (left) and 2 (up)."""
    assert data[:8] == b"\x89PNG\r\n\x1a\n"
    at, body, head = 8, b"", None
    while at < len(data):
        size, kind = struct.unpack(">I4s", data[at : at + 8])
        part = data[at + 8 : at + 8 + size]
        assert struct.unpack(">I", data[at + 8 + size : at + 12 + size])[0] == zlib.crc32(kind + part)
        if kind == b"IHDR":
            head = struct.unpack(">IIBBBBB", part)
        elif kind == b"IDAT":
            body += part
        at += 12 + size
    w, h, depth, kind, *rest = head
    assert depth == 8 and rest == [0, 0, 0]
    n = {0: 1, 2: 3}[kind]
    lines = np.frombuffer(zlib.decompress(body), np.uint8).reshape(h, 1 + w * n)
    out = np.zeros((h, w, n), np.uint8)
    for y, line in enumerate(lines):
        row = line[1:].reshape(w, n)
        if line[0] == 1:
            row = np.cumsum(row, axis=0, dtype=np.uint8)
        elif line[0] == 2:
            row = row + out[y - 1]
        else:
            assert line[0] == 0
        out[y] = row
    return out if n == 3 else out[:, :, 0]
