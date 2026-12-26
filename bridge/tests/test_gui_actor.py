import pytest

np = pytest.importorskip("numpy", reason="numpy comes with a model backend; CI installs only .[dev,live]")

from PIL import Image  # noqa: E402

from openskydive_bridge.gui_actor import fit_size, model_input, region_point, to_frame  # noqa: E402


def test_the_input_keeps_the_longer_side_within_bounds_in_whole_tokens():
    assert fit_size(1000, 500, 448, 28) == (448, 224)
    assert fit_size(100, 50, 448, 28) == (112, 56)
    assert model_input(Image.new("RGBA", (1000, 500))).size == (448, 224)
    assert model_input(Image.new("RGB", (448, 224))).mode == "RGB"


def test_the_best_region_wins_and_its_weighted_centre_is_returned():
    scores = np.zeros((4, 6))
    scores[0, 0] = 0.5  # a lone high patch
    scores[2, 3] = scores[2, 4] = 0.45  # a larger region with a lower mean
    u, v, mean, mass, cells = region_point(scores.ravel(), 6, 4)
    assert (u, v, mean, mass, cells) == pytest.approx((0.5 / 6, 0.5 / 4, 0.5, 0.5, 1))
    scores[0, 0] = 0.2
    u, v, mean, mass, cells = region_point(scores.ravel(), 6, 4)
    assert (u, v) == pytest.approx((4.0 / 6, 2.5 / 4)) and mean == pytest.approx(0.45)
    assert (mass, cells) == pytest.approx((0.9, 2))


def test_a_fraction_maps_to_the_frame_and_stays_inside_it():
    assert to_frame(0.5, 0.25, 200, 100) == pytest.approx((100, 25))
    x, y = to_frame(1.2, -0.1, 200, 100)
    assert 0 <= x < 200 and y == 0


def test_scores_that_are_not_numbers_or_do_not_fit_are_a_model_error_not_a_point():
    from openskydive_bridge.gui_actor import point_from_logits
    from openskydive_bridge.locate_model import ModelError

    for raw in ([float("nan")] * 4, [0.0, float("inf"), 0.0, 0.0], [1.0, 2.0, 3.0]):
        with pytest.raises(ModelError):
            point_from_logits(raw, 2, 2, 100, 100)
    found = point_from_logits([0.0, 0.0, 0.0, 9.0], 2, 2, 100, 100)
    assert 50 < found.x < 100 and 50 < found.y < 100 and found.confidence > 0.9


def logits_with(mass, target, total, rng=None):
    """Raw scores whose softmax puts ``mass`` evenly on the first ``target`` tokens and the rest
    evenly on the others."""
    p = np.full(total, (1 - mass) / (total - target))
    p[:target] = mass / target
    return np.log(p)


def test_the_score_is_the_probability_in_the_region_whatever_the_picture_or_target_size():
    from openskydive_bridge.gui_actor import point_from_logits

    for rows, columns in ((2, 4), (4, 10), (10, 16), (16, 32)):
        for target in (1, 2, 4):
            found = point_from_logits(logits_with(0.9, target, rows * columns), rows, columns, 100, 100)
            assert found.confidence == pytest.approx(0.9), (rows, columns, target)


def test_an_even_spread_scores_nothing_however_few_the_tokens():
    """Under the old score (the best token's share) 6 even tokens gave 0.17 and 1 token 1.0."""
    from openskydive_bridge.gui_actor import point_from_logits

    for rows, columns in ((1, 1), (1, 2), (2, 3), (16, 28)):
        found = point_from_logits(np.zeros(rows * columns), rows, columns, 100, 100)
        assert found.confidence == 0.0, (rows, columns)
    # most of the picture lit up is no better than an even spread
    assert point_from_logits(logits_with(0.95, 5, 8), 2, 4, 100, 100).confidence == 0.0
