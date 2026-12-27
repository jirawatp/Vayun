"""Windows live session adapter for the local Rust recognizer."""

import logging
import os
from pathlib import Path

from .speech_detect import Recognizer as SherpaSpotter, check_native

Spotter = SherpaSpotter
MODEL_DIR = "sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05"


def model_dir():
    configured = os.environ.get("VAYUN_VOICE_MODEL")
    path = Path(configured) if configured else Path.home() / ".cache/vayun/voice" / MODEL_DIR
    return path if (path / "tokens.txt").is_file() else None


def available():
    if model_dir() is None:
        return False
    try:
        check_native()
    except (OSError, AttributeError):
        return False
    return True


def default_spotter():
    path = model_dir()
    if path is None:
        return None
    try:
        return SherpaSpotter(path)
    except (OSError, AttributeError):
        logging.getLogger(__name__).info("Local command model unavailable")
        return None
