"""The brain's own picture code (windolive/picture.py).

The expected numbers were written down from Pillow 13.0.0, which this code
replaced, so the brain keeps seeing the screen as it did.
"""

import re
from pathlib import Path

import numpy as np
import pictures
import pytest

from windolive.picture import Picture, PictureError, bounds, difference, jpeg_size
from windolive.point.dexter import CURSOR, draw_pointer

ROOT = Path(__file__).resolve().parents[1]
SAMPLE = np.array(
    [[[(x * 47 + y * 31 + c * 13 + x * y * 7) % 256 for c in range(3)] for x in range(9)] for y in range(6)], np.uint8
)
GRAY = [
    [11, 58, 105, 152, 199, 216, 37, 84, 131],
    [42, 96, 150, 204, 78, 56, 110, 164, 218],
    [73, 134, 195, 76, 61, 122, 183, 214, 49],
    [104, 172, 240, 52, 120, 188, 76, 68, 136],
    [135, 210, 29, 104, 179, 74, 73, 148, 223],
    [166, 218, 74, 156, 238, 64, 146, 228, 54],
]
LARGE = [
    [6, 30, 67, 99, 131, 167, 205, 235, 155, 29, 65, 106, 129],
    [25, 52, 90, 126, 178, 180, 124, 115, 96, 79, 116, 166, 201],
    [50, 80, 124, 165, 175, 136, 61, 54, 91, 150, 189, 181, 160],
    [73, 105, 158, 204, 118, 54, 65, 110, 152, 181, 211, 130, 38],
    [96, 130, 190, 249, 119, 50, 112, 177, 157, 82, 74, 98, 126],
    [119, 168, 185, 106, 78, 101, 157, 134, 93, 64, 92, 160, 216],
    [144, 195, 184, 36, 79, 160, 205, 100, 62, 105, 170, 180, 165],
    [165, 203, 195, 80, 117, 193, 241, 107, 78, 157, 232, 147, 33],
]


def off_by(a, b) -> int:
    return int(np.abs(np.asarray(a, int) - np.asarray(b, int)).max())


def test_gray_is_the_same_gray():
    assert Picture(SAMPLE).gray().pixels.tolist() == GRAY


@pytest.mark.parametrize(
    ("size", "kernel", "expected"),
    [
        ((4, 3), "linear", [[76, 142, 122, 135], [136, 122, 122, 133], [158, 130, 122, 146]]),
        ((4, 3), "cubic", [[66, 150, 118, 137], [139, 121, 119, 132], [161, 130, 122, 146]]),
        ((13, 8), "cubic", LARGE),
    ],
)
def test_scaling_gives_the_same_pixels(size, kernel, expected):
    scaled = Picture(SAMPLE).gray().resize(size, kernel)
    assert scaled.size == size
    assert off_by(scaled.pixels, expected) <= 1  # the order of the two passes rounds differently


@pytest.mark.parametrize("kernel", ["linear", "cubic"])
def test_both_ways_of_adding_up_agree(monkeypatch, kernel):
    screen = Picture(np.random.default_rng(1).integers(0, 256, (120, 210, 3), np.uint8))
    for size in ((96, 60), (300, 200), (210, 50), (90, 120), (1, 1)):
        monkeypatch.setattr("windolive.picture._DENSE", 0)
        row_by_row = screen.resize(size, kernel).pixels
        monkeypatch.setattr("windolive.picture._DENSE", 1 << 60)
        assert np.array_equal(screen.resize(size, kernel).pixels, row_by_row), size


def test_scaling_keeps_a_flat_color_and_refuses_no_size():
    assert set(pictures.plain((500, 300), "white").resize((96, 60), "cubic").pixels.ravel()) == {255}
    with pytest.raises(ValueError):
        pictures.plain((5, 5)).resize((0, 5))


def test_a_crop_is_a_copy_and_black_outside():
    im = pictures.plain((10, 8), "white")
    part = im.crop((-2, 6, 3, 10))
    assert part.size == (5, 4)
    assert part.pixels[:, :, 0].tolist() == [[0, 0, 255, 255, 255]] * 2 + [[0] * 5] * 2
    part.pixels[:] = 9
    assert im.pixels.min() == 255
    assert im.crop((20, 20, 24, 23)).pixels.tolist() == np.zeros((3, 4, 3)).tolist()


def test_jpeg_there_and_back():
    x = np.linspace(0, 255, 160).astype(np.uint8)
    im = Picture(np.stack([np.tile(x, (90, 1))] * 3, axis=2))
    data = im.jpeg(90)
    assert data[:2] == b"\xff\xd8" and jpeg_size(data) == (160, 90)
    assert off_by(Picture.from_jpeg(data).pixels, im.pixels) <= 6
    gray = Picture.from_jpeg(im.gray().jpeg(90))  # one channel in, three out
    assert gray.pixels.shape == (90, 160, 3) and off_by(gray.pixels, im.pixels) <= 6


def test_the_clients_frame_can_be_read():
    data = (ROOT / "clients" / "core" / "fixtures" / "frame.jpg").read_bytes()
    assert Picture.from_jpeg(data).size == jpeg_size(data)


@pytest.mark.parametrize("cut", [slice(0, 0), slice(0, 60), slice(0, -2), slice(0, -40), slice(5, None)])
def test_a_damaged_jpeg_is_refused(cut):
    data = Picture(np.random.default_rng(2).integers(0, 256, (40, 60, 3), np.uint8)).jpeg(80)
    with pytest.raises(PictureError):
        Picture.from_jpeg(data[cut])


def test_a_png_holds_every_pixel():
    noise = np.random.default_rng(3).integers(0, 256, (30, 50, 3), np.uint8)
    ramp = np.tile(np.arange(50, dtype=np.uint8)[None, :, None], (30, 1, 3))
    for px in (noise, ramp, ramp.swapaxes(0, 1), noise[:, :, 0], noise[:1, :1]):
        assert np.array_equal(pictures.read_png(Picture(px).png()), px)


def test_a_screen_grab_with_gaps_between_rows():
    rows = [bytes([1, 2, 3, 0, 4, 5, 6, 255]), bytes([7, 8, 9, 0, 10, 11, 12, 0])]
    grab = rows[0] + b"gap!" + rows[1]  # the last row may end without its gap
    assert Picture.from_bgrx(grab, (2, 2), 12).pixels.tolist() == [[[3, 2, 1], [6, 5, 4]], [[9, 8, 7], [12, 11, 10]]]
    with pytest.raises(PictureError):
        Picture.from_bgrx(grab[:-1], (2, 2), 12)


def test_difference_and_bounds():
    a, b = pictures.plain((20, 10)), pictures.plain((20, 10))
    assert difference(a, b).max() == 0 and bounds(difference(a, b).any(axis=2)) is None
    pictures.paint(b, (3, 2, 7, 5), (0, 200, 0))
    assert difference(a, b).max() == difference(b, a).max() == 200
    assert bounds(difference(a, b).any(axis=2)) == (3, 2, 7, 5)


def test_the_pointer_is_drawn_and_clipped():
    im = pictures.plain((30, 30), (128, 128, 128))
    draw_pointer(im, 5, 4)
    assert im.pixels[4, 5].tolist() == [0, 0, 0] and im.pixels[4 + 6, 5 + 2].tolist() == [255, 255, 255]
    assert bounds((im.pixels != 128).any(axis=2)) == (5, 4, 5 + max(map(len, CURSOR)), 4 + len(CURSOR))
    draw_pointer(im, -3, 25)  # over two edges
    draw_pointer(im, 28, -4)


def test_pillow_is_gone():
    """Replaced for CVE-2026-137940, which had no fixed release."""
    named = re.compile(r"^\s*(?:from|import) PIL\b|^\s*\"?pillow\s*==", re.I | re.M)
    files = [ROOT / "pyproject.toml", *(ROOT / "scripts").glob("*.txt")]
    files += [p for d in ("src", "scripts", "tests") for p in (ROOT / d).rglob("*.py")]
    assert [str(p.relative_to(ROOT)) for p in files if named.search(p.read_text(encoding="utf-8"))] == []
