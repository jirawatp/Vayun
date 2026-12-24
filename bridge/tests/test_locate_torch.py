"""The PyTorch backend's device, precision, threads and memory check, with a stand-in for torch."""

from types import SimpleNamespace

import pytest

from openskydive_bridge.locate_model import BackendError, NotNow
from openskydive_bridge.locate_torch import PARAMETERS, WORKING, Settings, settings


def torch(cuda=False, mps=False, bf16=True, count=1, free_gb=24.0, shared=False):
    return SimpleNamespace(
        cuda=SimpleNamespace(is_available=lambda: cuda, device_count=lambda: count if cuda else 0,
                             is_bf16_supported=lambda: bf16,
                             mem_get_info=lambda index: (int(free_gb * 1e9), int(48e9)),
                             get_device_properties=lambda index: SimpleNamespace(is_integrated=shared)),
        backends=SimpleNamespace(mps=SimpleNamespace(is_available=lambda: mps)))


def plenty():
    return int(64e9)


def test_the_first_device_there_cuda_then_mps_then_cpu():
    assert settings({}, torch(cuda=True, mps=True), plenty) == Settings("cuda", "bfloat16", None)
    assert settings({}, torch(mps=True), plenty) == Settings("mps", "float16", None)
    assert settings({"VAYUN_LOCATE_DEVICE": "cpu"}, torch(), plenty) == Settings("cpu", "float32", None)
    assert settings({}, torch(cuda=True, bf16=False), plenty).dtype == "float16"


def test_a_device_can_be_named_and_is_not_swapped_for_another():
    env = {"VAYUN_LOCATE_DEVICE": "cpu"}
    assert settings(env, torch(cuda=True), plenty).device == "cpu"
    assert settings({"VAYUN_LOCATE_DEVICE": "cuda:1"}, torch(cuda=True, count=2), plenty).device == "cuda:1"
    for wanted, machine in (("cuda", torch(mps=True)), ("cuda:2", torch(cuda=True)), ("mps", torch()),
                            ("tpu", torch())):
        with pytest.raises(BackendError, match="VAYUN_LOCATE_DEVICE"):
            settings({"VAYUN_LOCATE_DEVICE": wanted}, machine, plenty)


def test_precision_and_threads_can_be_set():
    env = {"VAYUN_LOCATE_DEVICE": "cpu", "VAYUN_LOCATE_DTYPE": "bfloat16", "VAYUN_LOCATE_THREADS": "4"}
    assert settings(env, torch(), plenty) == Settings("cpu", "bfloat16", 4)
    for bad in ({"VAYUN_LOCATE_DTYPE": "int4"}, {"VAYUN_LOCATE_THREADS": "0"},
                {"VAYUN_LOCATE_THREADS": "many"}):
        with pytest.raises(BackendError):
            settings({"VAYUN_LOCATE_DEVICE": "cpu", **bad}, torch(), plenty)


def test_too_little_free_memory_is_not_now_with_the_numbers():
    with pytest.raises(NotNow, match=r"only 4.0 GB free on cuda; the model needs about 6.0 GB in bfloat16"):
        settings({}, torch(cuda=True, free_gb=4.0), plenty)
    with pytest.raises(NotNow, match="on cpu"):
        settings({"VAYUN_LOCATE_DEVICE": "cpu"}, torch(), lambda: int(8e9))  # float32: about 10.4 GB
    assert settings({}, torch(cuda=True, free_gb=6.5), plenty).device == "cuda"


def test_where_free_memory_cannot_be_read_it_goes_ahead():
    assert settings({}, torch(mps=True), lambda: None).device == "mps"


def test_what_it_needs_follows_the_precision():
    assert Settings("cpu", "float32", None).needs == PARAMETERS * 4 + WORKING
    assert Settings("cuda", "float16", None).needs == PARAMETERS * 2 + WORKING


def test_a_card_sharing_the_systems_memory_counts_what_the_system_can_give():
    """GB10 (line 4's Linux machine): mem_get_info said 16.0 GB free, which is MemFree; the page
    cache the system gives back on demand made MemAvailable 90.4 GB."""
    from openskydive_bridge.locate_torch import free_bytes

    gb10 = torch(cuda=True, free_gb=16.0, shared=True)
    assert free_bytes(gb10, "cuda", lambda: int(90.4e9)) == int(90.4e9)
    assert free_bytes(gb10, "cuda", lambda: None) == int(16.0e9)  # cannot read the system: the card's own figure
    own = torch(cuda=True, free_gb=4.0)
    assert free_bytes(own, "cuda", lambda: int(90.4e9)) == int(4.0e9)  # a card with its own memory
    with pytest.raises(NotNow):
        settings({}, torch(cuda=True, free_gb=4.0, shared=False), lambda: int(90e9))
    assert settings({}, torch(cuda=True, free_gb=2.0, shared=True), lambda: int(90e9)).device == "cuda"


def test_with_no_gpu_the_cpu_is_used_only_when_named():
    """About 1.9 s a frame on a 24-thread Xeon (line 4): too slow to offer unasked."""
    with pytest.raises(BackendError, match="VAYUN_LOCATE_DEVICE=cpu"):
        settings({}, torch(), plenty)
    assert settings({"VAYUN_LOCATE_DEVICE": "cpu"}, torch(), plenty).device == "cpu"
