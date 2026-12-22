"""Exercise the MSS decoder with generated pixels and no desktop access."""

from contextlib import nullcontext
from types import SimpleNamespace

import mss
import numpy as np
import pytest
from mss.screenshot import ScreenShot

from windolive.capture.backends import MSSBackend
from windolive.capture.gate import downscale
from windolive.picture import Picture
from windolive.types import DisplayGeometry


@pytest.mark.parametrize("max_edge", [3, 2])
def test_mss_reads_raw_pixels_without_retaining_the_capture_buffer(monkeypatch, max_edge):
    class Shot(ScreenShot):
        @property
        def bgra(self):
            pytest.fail("bgra copies the entire screen buffer")

    # Two rows with distinct color channels and unused fourth bytes.
    raw = bytearray([1, 2, 3, 0, 4, 5, 6, 255, 7, 8, 9, 80, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21])
    shot = Shot.from_size(raw, 3, 2)
    # The same six pixels, written red, green, blue.
    rgb = np.array([[[3, 2, 1], [6, 5, 4], [9, 8, 7]], [[12, 11, 10], [16, 15, 14], [20, 19, 18]]], np.uint8)
    expected = downscale(Picture(rgb), max_edge)
    monkeypatch.setattr(mss, "MSS", lambda: nullcontext(SimpleNamespace(grab=lambda region: shot)))

    image = MSSBackend().grab(DisplayGeometry(1, 0, 0, 3, 2, scale=1), max_edge)
    raw[:] = bytes(len(raw))  # A later grab can overwrite the buffer.
    assert image.size == expected.size
    assert np.array_equal(image.pixels, expected.pixels)
