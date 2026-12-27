"""The look of a whole control, at its place: what passes (hover, a pixel or two) and what stops (pressed, recoloured)."""

from PIL import Image

from openskydive_bridge.pixels import compare_look as compare, look

from .control_scenes import Button, Icon, page

CONTROL = (150, 200, 240, 228)  # the Next button's box in the window, as same_control would give it


def next_button(**changes):
    return page(Button("Next", 150, 200, **changes)).image


def test_the_same_control_hovered_or_redrawn_a_pixel_off_looks_the_same():
    kept = look(next_button(), CONTROL)
    assert compare(kept, next_button()).same
    assert compare(kept, next_button(fill=(236, 236, 240))).same  # under the pointer
    moved = page(Button("Next", 152, 201)).image
    assert compare(kept, moved).same


def test_a_pressed_or_recoloured_control_looks_different():
    kept = look(next_button(), CONTROL)
    pressed = compare(kept, next_button(fill=(190, 190, 196)))
    assert not pressed.same and pressed.tone > 26
    selected = compare(kept, next_button(fill=(40, 110, 240), ink=(255, 255, 255)))
    assert not selected.same


def test_an_icon_swapped_for_another_colour_looks_different():
    box = (100, 100, 122, 122)
    kept = look(page(Icon("mute", 100, 100, (220, 60, 60))).image, box)
    assert compare(kept, page(Icon("mute", 100, 100, (220, 60, 60))).image).same
    assert not compare(kept, page(Icon("mute", 100, 100, (60, 160, 80))).image).same


def test_a_control_that_no_longer_fits_in_the_picture_is_not_the_same():
    kept = look(next_button(), CONTROL)
    found = compare(kept, Image.new("RGB", (60, 60)))
    assert not found.same and found.shape is None and found.tone is None
    assert look(next_button(), (0, 0, 0, 0)) is None  # nothing left of it once kept inside the picture
