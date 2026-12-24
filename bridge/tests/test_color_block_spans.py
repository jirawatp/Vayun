"""Edge cases for the area clicker's per-candidate colour check. Only synthetic pictures."""

import pytest
from PIL import Image, ImageDraw

from openskydive_bridge import color_block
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


def test_area_search_grows_each_seed_once_and_rechecks_the_next_frame(monkeypatch):
    image = Image.new("RGB", (40, 20))
    area = (0, 0, *image.size)
    kept = Block((5, 5, 15, 15), BLUE, 0.0)
    other = Block((20, 5, 30, 15), BLUE, 0.0)
    image.paste(BLUE, kept.box)
    image.paste(BLUE, other.box)
    image.putpixel((35, 5), BLUE)  # too small
    seeds = []

    def record(image, x, y, bound):
        seeds.append((x, y))
        return grow(image, x, y, bound)

    monkeypatch.setattr(color_block, "grow", record)
    assert color_block.only(image, area, kept, [("ซื้อ", kept.box)]) == other
    assert seeds == [(5, 5), (20, 5), (35, 5)]
    assert color_block.only(image, area, kept, []) is None  # both eligible
    image.paste((0, 0, 0), other.box)
    assert color_block.only(image, area, kept, []) == kept


@pytest.mark.parametrize("reason", ["past_edge", "other_size", "text_on_block", "uneven", "other_colour"])
def test_search_and_point_checks_reject_the_same_lookalikes(reason):
    image = Image.new("RGB", (30, 30))
    area = (5, 5, 25, 25)
    kept = Block((5, 5, 15, 15), BLUE, 0.0)
    image.paste(BLUE, kept.box)
    lines = []
    if reason == "past_edge":
        image.putpixel((4, 5), BLUE)
    elif reason == "other_size":
        image.paste(BLUE, (15, 5, 18, 15))
    elif reason == "text_on_block":
        lines.append(("ยืนยัน", (6, 6, 8, 8)))
    elif reason == "uneven":
        image.paste((255, 255, 255), (8, 8, 11, 11))
    elif reason == "other_colour":
        # The seed passes the cheap colour filter but its neighbours shift the median.
        image.paste((83, 112, 211), kept.box)
        image.putpixel((5, 5), (63, 112, 211))
    assert color_block.matches(image, 5, 5, area, kept, lines).code == reason
    assert color_block.find(image, area, kept, lines) is None
    assert color_block.only(image, area, kept, lines) is None


@pytest.mark.parametrize("channel", range(3))
@pytest.mark.parametrize("sign", [-1, 1])
def test_swatch_limit_includes_the_boundary_on_each_channel_and_ignores_alpha(channel, sign):
    image = Image.new("RGBA", (20, 20))
    kept = Block(AREA, BLUE, 0.0)
    colour = list(BLUE)
    colour[channel] += sign * color_block.COLOUR
    image.paste((*colour, 0), AREA)
    assert color_block.only(image, AREA, kept, []).colour == tuple(colour)
    assert not color_block.changed(image, kept)
    colour[channel] += sign
    image.paste((*colour, 255), AREA)
    assert color_block.only(image, AREA, kept, []) is None
    assert color_block.changed(image, kept)
