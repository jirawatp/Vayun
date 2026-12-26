"""gui_actor_torch with small tensors: its own code runs, on transformers' real Qwen2-VL classes.

The model here is a tiny randomly initialised Qwen2-VL (2 layers, width 32), so the shapes, the
key names and the transformers-version branches are all walked; what the real weights answer is
for the desktop checks. Without torch (as in CI) the torch tests are skipped, with that reason.
"""

import importlib.util
import math

import pytest

np = pytest.importorskip("numpy", reason="numpy comes with a model backend; CI installs only .[dev,live]")

needs_torch = pytest.mark.skipif(importlib.util.find_spec("torch") is None,
                                 reason="torch is not installed: the PyTorch backend's tensors cannot be built")


def test_the_precision_argument_follows_the_transformers_version():
    from openskydive_bridge.gui_actor_torch import precision

    assert precision("4.52.4", "bf16") == {"torch_dtype": "bf16"}
    assert precision("4.55.9", "bf16") == {"torch_dtype": "bf16"}
    assert precision("4.56.0", "bf16") == {"dtype": "bf16"}
    assert precision("5.27.1", "bf16") == {"dtype": "bf16"}


def test_the_rope_index_gets_its_arguments_by_name_and_the_token_types_when_given():
    from openskydive_bridge.gui_actor_torch import rope_arguments

    old = {"input_ids": 1, "image_grid_thw": 2, "attention_mask": 3, "pixel_values": 4}
    assert rope_arguments(old) == {"input_ids": 1, "image_grid_thw": 2, "attention_mask": 3}
    assert rope_arguments({**old, "mm_token_type_ids": 5})["mm_token_type_ids"] == 5


@needs_torch
def test_image_features_come_as_a_tuple_in_4x_and_inside_an_output_in_5x():
    import torch
    from types import SimpleNamespace

    from openskydive_bridge.gui_actor_torch import image_features

    parts = (torch.ones(4, 8), torch.zeros(2, 8))
    assert image_features(parts, torch).shape == (6, 8)
    assert image_features(SimpleNamespace(pooler_output=parts, last_hidden_state=torch.ones(24, 4)), torch).shape == (6, 8)
    with pytest.raises(ValueError):
        image_features(torch.ones(2, 3, 4), torch)


def head_weights(torch, width, generator):
    def w(*shape):
        return torch.randn(*shape, generator=generator) * 0.2

    return {"self_attention.in_proj_weight": w(3 * width, width), "self_attention.in_proj_bias": w(3 * width),
            "self_attention.out_proj.weight": w(width, width), "self_attention.out_proj.bias": w(width),
            "layer_norm.weight": 1 + w(width), "layer_norm.bias": w(width),
            **{f"projection_{side}.{i}.{kind}": (w(width, width) if kind == "weight" else w(width))
               for side in ("enc", "dec") for i in (0, 2) for kind in ("weight", "bias")}}


@needs_torch
def test_the_pointer_head_computes_what_gui_actors_own_head_does():
    """GUI-Actor's ``VisionHead_MultiPatch`` in eval mode, built from torch.nn with the same weights."""
    import torch
    from torch import nn

    from openskydive_bridge.gui_actor_torch import PointerHead

    width, generator = 32, torch.Generator().manual_seed(1)
    weights = head_weights(torch, width, generator)
    attention = nn.MultiheadAttention(width, 8, batch_first=True).eval()
    norm = nn.LayerNorm(width)
    enc_mlp, dec_mlp = (nn.Sequential(nn.Linear(width, width), nn.GELU(), nn.Linear(width, width)) for _ in "ed")
    with torch.no_grad():
        attention.in_proj_weight.copy_(weights["self_attention.in_proj_weight"])
        attention.in_proj_bias.copy_(weights["self_attention.in_proj_bias"])
        attention.out_proj.weight.copy_(weights["self_attention.out_proj.weight"])
        attention.out_proj.bias.copy_(weights["self_attention.out_proj.bias"])
        norm.weight.copy_(weights["layer_norm.weight"])
        norm.bias.copy_(weights["layer_norm.bias"])
        for side, mlp in (("enc", enc_mlp), ("dec", dec_mlp)):
            for i in (0, 2):
                mlp[i].weight.copy_(weights[f"projection_{side}.{i}.weight"])
                mlp[i].bias.copy_(weights[f"projection_{side}.{i}.bias"])
        enc, dec = torch.randn(6, width, generator=generator), torch.randn(1, width, generator=generator)
        context = norm(enc[None] + attention(enc[None], enc[None], enc[None], need_weights=False)[0])[0]
        expected = dec_mlp(dec) @ enc_mlp(context).T / math.sqrt(width)
        found = PointerHead(weights, torch).logits(enc, dec)
    assert found.shape == (1, 6)
    assert torch.allclose(found, expected, atol=1e-5)


IMAGE, VIDEO, START, POINTER = 290, 291, 292, 295


def tiny_model(torch):
    from transformers import Qwen2VLConfig, Qwen2VLForConditionalGeneration

    text = dict(hidden_size=32, intermediate_size=64, num_hidden_layers=2, num_attention_heads=4,
                num_key_value_heads=2, vocab_size=300, rope_scaling={"type": "mrope", "mrope_section": [2, 1, 1]})
    vision = dict(depth=1, embed_dim=16, hidden_size=32, num_heads=2, mlp_ratio=2, patch_size=14,
                  spatial_merge_size=2, temporal_patch_size=2, in_channels=3)
    config = Qwen2VLConfig(text_config=text, vision_config=vision, image_token_id=IMAGE, video_token_id=VIDEO,
                           vision_start_token_id=START, **text)
    torch.manual_seed(0)
    return Qwen2VLForConditionalGeneration(config).eval()


def encoded_input(torch, rows=2, columns=3, with_types=True):
    """What the processor gives for one picture of rows x columns image tokens (2x2 merged 14 px patches)."""
    tokens = rows * columns
    ids = [5, 6, START] + [IMAGE] * tokens + [7, 8, 9, POINTER]
    encoded = {"input_ids": torch.tensor([ids]), "attention_mask": torch.ones(1, len(ids), dtype=torch.long),
               "image_grid_thw": torch.tensor([[1, 2 * rows, 2 * columns]]),
               "pixel_values": torch.randn(4 * tokens, 3 * 2 * 14 * 14, generator=torch.Generator().manual_seed(2))}
    if with_types:
        encoded["mm_token_type_ids"] = torch.tensor([[int(t == IMAGE) for t in ids]])
    return encoded


def tiny_actor(torch):
    from openskydive_bridge.gui_actor_torch import GuiActorTorch, PointerHead

    actor = GuiActorTorch.__new__(GuiActorTorch)  # its loading needs the real files; the pass is what runs here
    actor.torch, actor.model = torch, tiny_model(torch)
    actor.inner = actor.model.model
    actor.head = PointerHead(head_weights(torch, 32, torch.Generator().manual_seed(3)), torch)
    actor.image_id, actor.pad_id = IMAGE, POINTER
    return actor


@needs_torch
def test_one_pass_scores_every_image_token_on_the_installed_transformers():
    import torch
    import transformers

    actor = tiny_actor(torch)
    five = int(transformers.__version__.split(".")[0]) >= 5
    with torch.inference_mode():
        raw, rows, columns = actor.scores(encoded_input(torch, with_types=five))
    assert (rows, columns) == (2, 3) and raw.shape == (6,) and np.all(np.isfinite(raw))


@needs_torch
def test_the_head_sees_the_image_features_and_the_pointer_tokens_state():
    """Changing the picture or the words before the pointer changes the scores; the scores are the head's."""
    import torch
    import transformers

    actor = tiny_actor(torch)
    five = int(transformers.__version__.split(".")[0]) >= 5
    with torch.inference_mode():
        first = actor.scores(encoded_input(torch, with_types=five))[0]
        other_picture = encoded_input(torch, with_types=five)
        other_picture["pixel_values"] = other_picture["pixel_values"] + 1
        second = actor.scores(other_picture)[0]
        other_words = encoded_input(torch, with_types=five)
        other_words["input_ids"][0, -2] = 10
        third = actor.scores(other_words)[0]
    assert not np.allclose(first, second) and not np.allclose(first, third)


@needs_torch
def test_a_prompt_without_the_pointer_token_or_with_the_wrong_number_of_image_tokens_is_an_error():
    import torch
    import transformers

    actor = tiny_actor(torch)
    five = int(transformers.__version__.split(".")[0]) >= 5
    no_pointer = encoded_input(torch, with_types=five)
    no_pointer["input_ids"][0, -1] = 9
    with torch.inference_mode(), pytest.raises(ValueError, match="pointer_pad"):
        actor.scores(no_pointer)
    short = encoded_input(torch, with_types=five)
    short["image_grid_thw"] = torch.tensor([[1, 2, 2]])
    short["pixel_values"] = short["pixel_values"][:4]
    with torch.inference_mode(), pytest.raises(Exception):
        actor.scores(short)
