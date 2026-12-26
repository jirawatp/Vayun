"""gui_actor_mlx's pointer head with small arrays, against GUI-Actor's head written out in numpy.

Everything in gui_actor_mlx needs mlx (and the model mlx-vlm); without it (CI, or a Mac where
it is not installed yet) these are skipped with that reason. The numpy reference itself is
checked here too, so it can stand in for GUI-Actor's ``VisionHead_MultiPatch``.
"""

import importlib.util
import math

import pytest

np = pytest.importorskip("numpy", reason="numpy comes with a model backend; CI installs only .[dev,live]")

needs_mlx = pytest.mark.skipif(importlib.util.find_spec("mlx") is None,
                               reason="mlx is not installed: the MLX backend's arrays cannot be built")


def reference(weights, enc, dec, heads=8):
    """``VisionHead_MultiPatch.forward`` in eval mode: self-attention over the image tokens, a
    residual and layer norm, then the pointer's projection against each token's, scaled."""
    d = enc.shape[1]
    n, size = enc.shape[0], d // heads
    q, k, v = np.split(enc @ weights["self_attention.in_proj_weight"].T + weights["self_attention.in_proj_bias"], 3, -1)
    q, k, v = (t.reshape(n, heads, size).transpose(1, 0, 2) for t in (q, k, v))
    scores = q @ k.transpose(0, 2, 1) / math.sqrt(size)
    scores = np.exp(scores - scores.max(-1, keepdims=True))
    scores /= scores.sum(-1, keepdims=True)
    a = (scores @ v).transpose(1, 0, 2).reshape(n, d)
    a = a @ weights["self_attention.out_proj.weight"].T + weights["self_attention.out_proj.bias"]
    x = enc + a
    x = (x - x.mean(-1, keepdims=True)) / np.sqrt(x.var(-1, keepdims=True) + 1e-5)
    ctx = x * weights["layer_norm.weight"] + weights["layer_norm.bias"]

    def mlp(x, side):
        h = x @ weights[f"projection_{side}.0.weight"].T + weights[f"projection_{side}.0.bias"]
        h = 0.5 * h * (1 + np.vectorize(math.erf)(h / math.sqrt(2)))  # exact GELU, as torch.nn.GELU()
        return h @ weights[f"projection_{side}.2.weight"].T + weights[f"projection_{side}.2.bias"]

    return mlp(dec, "dec") @ mlp(ctx, "enc").T / math.sqrt(d)


def weights_and_input(width=32, tokens=6, seed=1):
    rng = np.random.default_rng(seed)

    def w(*shape):
        return (rng.standard_normal(shape) * 0.2).astype(np.float32)

    weights = {"self_attention.in_proj_weight": w(3 * width, width), "self_attention.in_proj_bias": w(3 * width),
               "self_attention.out_proj.weight": w(width, width), "self_attention.out_proj.bias": w(width),
               "layer_norm.weight": 1 + w(width), "layer_norm.bias": w(width),
               **{f"projection_{side}.{i}.{kind}": (w(width, width) if kind == "weight" else w(width))
                  for side in ("enc", "dec") for i in (0, 2) for kind in ("weight", "bias")}}
    return weights, w(tokens, width), w(1, width)


def test_the_reference_head_scores_every_image_token():
    weights, enc, dec = weights_and_input()
    found = reference(weights, enc, dec)
    assert found.shape == (1, 6) and np.all(np.isfinite(found))


@pytest.mark.skipif(importlib.util.find_spec("torch") is None,
                    reason="torch is not installed: the reference is checked against torch.nn here")
def test_the_reference_is_gui_actors_head_built_from_torch_nn():
    import torch
    from torch import nn

    weights, enc, dec = weights_and_input()
    t = {key: torch.from_numpy(value) for key, value in weights.items()}
    attention = nn.MultiheadAttention(32, 8, batch_first=True).eval()
    norm = nn.LayerNorm(32)
    mlps = {side: nn.Sequential(nn.Linear(32, 32), nn.GELU(), nn.Linear(32, 32)) for side in ("enc", "dec")}
    with torch.no_grad():
        attention.in_proj_weight.copy_(t["self_attention.in_proj_weight"])
        attention.in_proj_bias.copy_(t["self_attention.in_proj_bias"])
        attention.out_proj.weight.copy_(t["self_attention.out_proj.weight"])
        attention.out_proj.bias.copy_(t["self_attention.out_proj.bias"])
        norm.weight.copy_(t["layer_norm.weight"])
        norm.bias.copy_(t["layer_norm.bias"])
        for side, mlp in mlps.items():
            for i in (0, 2):
                mlp[i].weight.copy_(t[f"projection_{side}.{i}.weight"])
                mlp[i].bias.copy_(t[f"projection_{side}.{i}.bias"])
        e, d = torch.from_numpy(enc), torch.from_numpy(dec)
        context = norm(e[None] + attention(e[None], e[None], e[None], need_weights=False)[0])[0]
        expected = (mlps["dec"](d) @ mlps["enc"](context).T / math.sqrt(32)).numpy()
    assert np.allclose(reference(weights, enc, dec), expected, atol=1e-4)


@needs_mlx
@pytest.mark.parametrize("device, atol", [("cpu", 1e-4), ("gpu", 5e-3)])
def test_the_mlx_head_computes_what_gui_actors_head_does(device, atol):
    """On the CPU to 1e-4. Apple's GPU multiplies float32 matrices less exactly: on an M-series Mac with mlx
    0.32.5 these logits came out up to 1.3e-3 off (0.3%), which moves no point. The CPU case holds the formula
    (an approximate GELU would fail it there); the GPU case checks the device the model runs on."""
    import mlx.core as mx

    from openskydive_bridge.gui_actor_mlx import PointerHead

    if device == "gpu" and not mx.metal.is_available():
        pytest.skip("no Metal GPU here")
    weights, enc, dec = weights_and_input()
    with mx.stream(getattr(mx, device)):
        head = PointerHead({key: mx.array(value) for key, value in weights.items()}, 32)
        found = np.asarray(head.logits(mx.array(enc), mx.array(dec)))
    assert found.shape == (1, 6)
    # mlx.nn.gelu is the exact GELU, as torch.nn.GELU() in GUI-Actor
    expected = reference(weights, enc, dec)
    assert np.allclose(found, expected, atol=atol)
    assert np.argmax(found) == np.argmax(expected)  # the point it picks
