"""Screen pictures: decode and encode JPEG, crop, scale, compare.

A picture is a numpy array of 8-bit pixels. simplejpeg (libjpeg-turbo) reads
and writes the JPEGs; everything else is a few lines of numpy. Only what the
brain needs is here: there is one input format, the JPEG frames of the client.
"""

from __future__ import annotations

import struct
import zlib

import numpy as np
import simplejpeg

Box = tuple[int, int, int, int]  # x0, y0, x1, y1; the right and bottom edges are outside

# The fixed-point precision of the scaler's weights: 8 bits of pixel and 2 of
# headroom fit beside them in 32 bits.
_BITS = 22
# Up to this many products, one matrix product beats adding row by row.
_DENSE = 50_000_000


class PictureError(OSError):
    """The data is not a picture that can be read."""


def _linear(x):
    return np.maximum(1.0 - np.abs(x), 0.0)


def _cubic(x):
    x = np.abs(x)
    near = (1.5 * x - 2.5) * x * x + 1
    far = ((-0.5 * x + 2.5) * x - 4) * x + 2
    return np.where(x < 1, near, np.where(x < 2, far, 0.0))


_FILTERS = {"linear": (_linear, 1.0), "cubic": (_cubic, 2.0)}


def _weights(old: int, new: int, kernel: str) -> tuple[np.ndarray, np.ndarray]:
    """For each new pixel, the first old pixel it reads and its fixed-point
    weights. Scaling down widens the filter, so no old pixel is skipped."""
    curve, reach = _FILTERS[kernel]
    scale = old / new
    wide = max(scale, 1.0)
    reach *= wide
    center = (np.arange(new) + 0.5) * scale
    first = np.maximum((center - reach + 0.5).astype(np.int64), 0)
    last = np.minimum((center + reach + 0.5).astype(np.int64), old)
    at = first[:, None] + np.arange(int((last - first).max()))
    w = np.where(at < last[:, None], curve((at - center[:, None] + 0.5) / wide), 0.0)
    w /= w.sum(axis=1, keepdims=True)
    return first, np.trunc(w * (1 << _BITS) + np.copysign(0.5, w)).astype(np.int32)


def _scale_rows(px: np.ndarray, new: int, kernel: str) -> np.ndarray:
    old = px.shape[0]
    if old == new:
        return px
    first, weights = _weights(old, new, kernel)
    if new * px.size <= _DENSE:
        # The same sums as one matrix product; whole numbers this small are
        # exact in 64-bit floats.
        table = np.zeros((new, old + weights.shape[1]))
        table[np.arange(new)[:, None], first[:, None] + np.arange(weights.shape[1])] = weights
        total = table[:, :old] @ px.reshape(old, -1).astype(np.float64)
        total = np.floor((total + (1 << (_BITS - 1))) / (1 << _BITS))
        return np.clip(total, 0, 255).astype(np.uint8).reshape(new, *px.shape[1:])
    out = np.empty((new, *px.shape[1:]), np.uint8)
    total = np.empty(px.shape[1:], np.int32)
    part = np.empty(px.shape[1:], np.int32)
    for i in range(new):
        total.fill(1 << (_BITS - 1))
        for row, w in zip(px[first[i] :], weights[i]):
            if w:
                np.multiply(row, w, out=part, dtype=np.int32)
                total += part
        out[i] = np.clip(total >> _BITS, 0, 255)
    return out


class Picture:
    """8-bit pixels, height x width x 3 (RGB) or height x width (gray)."""

    __slots__ = ("pixels",)

    def __init__(self, pixels: np.ndarray):
        self.pixels = pixels

    # -------------------------------------------------------------- made from
    @classmethod
    def new(cls, size: tuple[int, int], color: tuple[int, int, int] = (0, 0, 0)) -> Picture:
        px = np.empty((size[1], size[0], 3), np.uint8)
        px[:] = color
        return cls(px)

    @classmethod
    def from_jpeg(cls, data: bytes) -> Picture:
        """The whole picture, or PictureError (also when the data is cut short)."""
        try:
            return cls(simplejpeg.decode_jpeg(data, "RGB"))
        except ValueError as exc:
            raise PictureError(f"cannot read the JPEG: {exc}") from exc

    @classmethod
    def from_bgrx(cls, data, size: tuple[int, int], row_bytes: int | None = None) -> Picture:
        """A copy of a screen grab: 4 bytes a pixel, the fourth unused, with
        `row_bytes` from one row to the next (default: no gap)."""
        w, h = size
        row = row_bytes or w * 4
        raw = np.frombuffer(data, np.uint8)
        if len(raw) < row * (h - 1) + w * 4:
            raise PictureError("the grab holds fewer pixels than its size says")
        rows = np.lib.stride_tricks.as_strided(raw, (h, w, 4), (row, 4, 1), writeable=False)
        return cls(rows[:, :, 2::-1].copy())

    # ------------------------------------------------------------------ facts
    @property
    def width(self) -> int:
        return self.pixels.shape[1]

    @property
    def height(self) -> int:
        return self.pixels.shape[0]

    @property
    def size(self) -> tuple[int, int]:
        return self.width, self.height

    # ---------------------------------------------------------------- changed
    def gray(self) -> Picture:
        if self.pixels.ndim == 2:
            return self
        out = np.empty(self.pixels.shape[:2], np.uint8)
        for y in range(0, self.height, 16):  # a few rows at a time stay in the CPU's cache
            px = self.pixels[y : y + 16].astype(np.uint32)
            total = px[:, :, 0] * 19595 + px[:, :, 1] * 38470 + px[:, :, 2] * 7471  # ITU-R 601
            out[y : y + 16] = (total + 0x8000) >> 16
        return Picture(out)

    def crop(self, box: Box) -> Picture:
        """That region as its own picture; what lies outside is black."""
        x0, y0, x1, y1 = box
        inside = self.pixels[max(0, y0) : max(0, y1), max(0, x0) : max(0, x1)]
        out = np.zeros((max(0, y1 - y0), max(0, x1 - x0), *self.pixels.shape[2:]), np.uint8)
        top, left = max(0, -y0), max(0, -x0)
        out[top : top + inside.shape[0], left : left + inside.shape[1]] = inside
        return Picture(out)

    def resize(self, size: tuple[int, int], kernel: str = "linear") -> Picture:
        w, h = size
        if w < 1 or h < 1 or not self.pixels.size:
            raise ValueError(f"cannot scale {self.size} to {size}")
        px = self.pixels
        # Fewer rows first: whole rows are quick to add up, and the columns
        # (which need the picture turned) are then done on less.
        if h < self.height:
            px = _scale_rows(px, h, kernel)
        if w != self.width:
            px = np.ascontiguousarray(px.swapaxes(0, 1))
            px = np.ascontiguousarray(_scale_rows(px, w, kernel).swapaxes(0, 1))
        return Picture(_scale_rows(px, h, kernel))

    # ----------------------------------------------------------------- output
    def jpeg(self, quality: int) -> bytes:
        gray = self.pixels.ndim == 2
        px = np.ascontiguousarray(self.pixels[:, :, None] if gray else self.pixels)
        return simplejpeg.encode_jpeg(px, quality, "GRAY" if gray else "RGB", "Gray" if gray else "420")

    def png(self) -> bytes:
        """Lossless, each row with whichever simple filter leaves the least."""
        h, w = self.pixels.shape[:2]
        rows = self.pixels.reshape(h, -1)
        step = rows.shape[1] // w
        left, up = rows.copy(), rows.copy()
        left[:, step:] -= rows[:, :-step]
        up[1:] -= rows[:-1]
        tries = np.stack([rows, left, up])
        best = np.abs(tries.astype(np.int8).astype(np.int32)).sum(axis=2).argmin(axis=0)
        lines = np.empty((h, rows.shape[1] + 1), np.uint8)
        lines[:, 0] = best  # PNG's own numbers: 0 none, 1 left, 2 up
        lines[:, 1:] = tries[best, np.arange(h)]

        def chunk(kind: bytes, body: bytes) -> bytes:
            return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

        head = struct.pack(">IIBBBBB", w, h, 8, 0 if self.pixels.ndim == 2 else 2, 0, 0, 0)
        return (
            b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", head)
            + chunk(b"IDAT", zlib.compress(lines.tobytes()))
            + chunk(b"IEND", b"")
        )


def jpeg_size(data: bytes) -> tuple[int, int]:
    """(width, height) from the header alone, before any pixel is decoded."""
    try:
        h, w, _, _ = simplejpeg.decode_jpeg_header(data)
    except ValueError as exc:
        raise PictureError(f"cannot read the JPEG: {exc}") from exc
    return w, h


def difference(a: Picture, b: Picture) -> np.ndarray:
    """How far apart each pixel is, 0..255; where the sizes differ, the shared part."""
    h, w = min(a.height, b.height), min(a.width, b.width)
    x, y = a.pixels[:h, :w], b.pixels[:h, :w]
    return np.maximum(x, y) - np.minimum(x, y)


def bounds(mask: np.ndarray) -> Box | None:
    """The smallest box around the True pixels, or None when there are none."""
    ys, xs = np.flatnonzero(mask.any(axis=1)), np.flatnonzero(mask.any(axis=0))
    if not len(ys):
        return None
    return int(xs[0]), int(ys[0]), int(xs[-1]) + 1, int(ys[-1]) + 1
