"""Edge cases for the area clicker's per-candidate colour check. Only synthetic pictures."""

import pytest
from PIL import Image, ImageDraw

from openskydive_bridge.color_block import TOLERANCE, Block, grow

BLUE = (43, 112, 211)
AREA = (3, 4, 15, 16)


@pytest.mark.parametrize("channel", range(3))
@pytest.mark.parametrize("sign", [-1, 1])
def test_connected_pixels_must_be_within_tolerance_of_seed_on_every_channel(channel, sign):
    image = Image.new("RGB", (20, 20))
    image.paste(BLUE, (4, 5, 10, 11))
    for i in (0, 1):
        colour = list(BLUE)
        colour[channel] += sign * (TOLERANCE + i)
        image.putpixel((10 + i, 7), tuple(colour))
    assert grow(image, 6, 6, AREA).box == (4, 5, 11, 11)


def test_split_and_rejoined_spans_can_reach_back_up_the_other_side():
    image = Image.new("RGB", (20, 20))
    draw = ImageDraw.Draw(image)
    draw.line([(4, 7), (4, 13), (12, 13), (12, 5)], fill=BLUE)
    draw.line([(4, 10), (12, 10)], fill=BLUE)
    image.putpixel((13, 4), BLUE)  # diagonal only
    image.putpixel((3, 5), BLUE)   # separate island
    block = grow(image, 4, 7, AREA)
    assert block.box == (4, 5, 13, 14)
    assert block.spread > 0  # statistics still include the holes in the bounding box


@pytest.mark.parametrize("outside", [(2, 9), (15, 9), (9, 3), (9, 16)])
def test_one_adjacent_pixel_outside_the_bound_is_enough_to_refuse(outside):
    image = Image.new("RGB", (20, 20))
    image.paste(BLUE, AREA)
    image.putpixel((2, 3), BLUE)  # outside at a diagonal only
    assert grow(image, 7, 7, AREA) == Block(AREA, BLUE, 0.0)
    image.putpixel(outside, BLUE)
    assert grow(image, 7, 7, AREA).code == "too_large"


def test_at_actual_image_edges_alpha_is_ignored_and_rows_do_not_wrap():
    image = Image.new("RGBA", (12, 8))
    image.paste((*BLUE, 255), (0, 0, 6, 8))
    image.putpixel((5, 0), (*BLUE, 0))
    image.putpixel((11, 6), (*BLUE, 255))
    bound = (0, 0, *image.size)
    assert grow(image, 5, 0, bound) == Block((0, 0, 6, 8), BLUE, 0.0)
    assert grow(image, 11, 6, bound).code == "too_small"
    assert grow(image, 12, 7, bound).code == "outside_area"
