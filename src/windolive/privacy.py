"""Frame privacy guard for tests and benchmarks against one target app.

In Private mode (`--target-app NAME --capture app`), the client must send only that app's windows at their
screen positions, everything else black. `lit_outside` measures how much of a
frame is lit outside a box around the app, so a run can refuse to continue
when capture is not limited to the target. This is a heuristic check on one
observed frame (a padded box, 2% tolerance), not proof that every frame is
isolated; the enforcement is the client's per-frame window mask.
"""

from __future__ import annotations

import time

import numpy as np

from .picture import Picture

LIT = 24  # gray level above which a pixel counts as content
MAX_LIT_OUTSIDE = 0.02


def lit_outside(jpeg: bytes, box: tuple[int, int, int, int]) -> float:
    """Share of lit pixels outside `box` (x0, y0, x1, y1) in frame pixels."""
    return _lit_share(Picture.from_jpeg(jpeg), [box])


def box_around(
    points: list[tuple[int, int, int, int]], margin_x: int = 60, margin_y: int = 80
) -> tuple[int, int, int, int]:
    """Box around element rects (x, y, w, h) plus margins for window chrome."""
    return (
        min(p[0] for p in points) - margin_x,
        min(p[1] for p in points) - margin_y,
        max(p[0] + p[2] for p in points) + margin_x,
        max(p[1] + p[3] for p in points) + margin_y,
    )


def lit_outside_rects(jpeg: bytes, rects: list[list[int]], pad: int = 6) -> float:
    """Share of lit pixels outside the union of window rects [x, y, w, h]
    (each grown by `pad` px for JPEG bleed at the mask edge)."""
    return _lit_outside_rects(Picture.from_jpeg(jpeg), rects, pad)


def _lit_outside_rects(im: Picture, rects: list[list[int]], pad: int = 6) -> float:
    return _lit_share(im, [(x - pad, y - pad, x + w + pad, y + h + pad) for x, y, w, h in rects])


def _lit_share(im: Picture, boxes) -> float:
    """Share of lit pixels among those outside every box. A box holds its
    right and bottom edges too, and is clipped to the picture."""
    outside = np.ones((im.height, im.width), bool)
    for x0, y0, x1, y1 in boxes:
        outside[max(0, y0) : max(0, y1 + 1), max(0, x0) : max(0, x1 + 1)] = False
    lit = im.gray().pixels > LIT
    return int(np.count_nonzero(lit & outside)) / max(1, int(np.count_nonzero(outside)))


def _rects(rects) -> list[list[int]]:
    return [list(map(int, r)) for r in rects if isinstance(r, list) and len(r) == 4 and r[2] > 0 and r[3] > 0]


class FrameGuard:
    """Per-frame check installed on a Session: a frame passes only when it
    shows nothing lit outside the target's window rects, which the client's
    AX answer gives in the pixels of one frame size. The capture crop can
    change size (a region switch), so rects are kept per frame size; a frame
    of a size not learned yet is held back (dropped, `unknown` set so the
    session can ask AX again); held frames for more than `max_held_s` in a
    row trip the guard (also checked by `held_too_long`, since held frames
    may stop arriving). A frame that fails the check against known
    rects trips the guard: it and every later frame are refused, and the
    owner (the bench) stops the whole run. Fails closed: no rects means
    nothing passes."""

    def __init__(self, rects: list[list[int]] | None = None, size: tuple[int, int] | None = None, limit: float = 0.005):
        self.by_size: dict[tuple[int, int], list[list[int]]] = {}
        self.unknown: tuple[int, int] | None = None
        self.any_size = _rects(rects or []) if size is None else []  # rects valid for every size (tests)
        if size is not None:
            self.learn(size, rects or [])
        self.limit = limit
        self.passed = 0
        self.blocked = 0  # failed the check against known rects (trips the guard)
        self.held = 0  # unknown frame size, waiting for rects
        self.held_since: float | None = None  # start of the current run of held frames
        self.max_held_s = 2.0  # held longer than this in a row trips the guard
        self.tripped: str | None = None
        self.worst = 0.0
        self.log: list[tuple[int, int, float, bool]] = []  # (w, h, lit outside, passed), first 64 frames

    def held_too_long(self) -> bool:
        """Trip if the current run of held frames is older than the limit,
        even when no new frame has arrived to notice it."""
        if not self.tripped and self.held_since is not None and time.monotonic() - self.held_since > self.max_held_s:
            self.tripped = f"frames held (unknown size) for over {self.max_held_s:g} s"
        return bool(self.tripped)

    def learn(self, size, rects) -> None:
        r = _rects(rects)
        if r and isinstance(size, (list, tuple)) and len(size) == 2:
            self.by_size[(int(size[0]), int(size[1]))] = r
            if self.unknown == tuple(size):
                self.unknown = None

    def __call__(self, jpeg: bytes) -> bool:
        if self.tripped:
            self.blocked += 1
            return False
        im = Picture.from_jpeg(jpeg)
        size = im.size
        rects = self.by_size.get(size) or self.any_size
        frac = _lit_outside_rects(im, rects) if rects else 1.0
        ok = bool(rects) and frac <= self.limit
        if len(self.log) < 64:
            self.log.append((size[0], size[1], round(frac, 4), ok))
        now = time.monotonic()
        if not rects:
            self.unknown = size
            self.held += 1
            if self.held_since is None:
                self.held_since = now
            elif now - self.held_since > self.max_held_s:
                self.tripped = f"frames held (unknown size {size[0]}x{size[1]}) for over {self.max_held_s:g} s"
            return False
        self.held_since = None
        self.worst = max(self.worst, frac)
        if ok:
            self.passed += 1
        else:
            self.blocked += 1
            self.tripped = f"{size[0]}x{size[1]} frame {frac:.2%} lit outside the target's windows"
        return ok


def check(jpeg: bytes, box: tuple[int, int, int, int], limit: float = MAX_LIT_OUTSIDE) -> None:
    frac = lit_outside(jpeg, box)
    if frac > limit:
        raise RuntimeError(f"frame shows content outside the target app ({frac:.1%} lit); refusing to continue")
