"""Check Python agent dependencies, the native helper and the contents of the deployed bridge.

Run it with PYTHONPATH set to the bridge folder being checked.
"""

import importlib
import importlib.machinery
import importlib.util
import os
import platform
import subprocess
import sys
from pathlib import Path

import openskydive_bridge
from openskydive_bridge.runtime_probe import runtime_problem

# The reference implementation lives only in tests. Check the package found on
# the runtime's own import path, including stale files in a staged application.
# The driver's computer_use_mcp package is independent and still required.
for module in ("mcp_server", "mcp_plan", "mcp_forms", "remote_control", "remote_state", "app_link", "decision_model"):
    if importlib.util.find_spec(f"openskydive_bridge.{module}") is not None:
        sys.exit(f"Retired Python MCP module in the bridge package: {module}")

# bundle-runtime.ps1 first checks the full source tree. The paired runtime
# and bridge in the staged Windows app must omit the old setup and doctor entry points
# and the replaced pixel and speech helpers, plus code used only on Linux and macOS.
prefix = Path(sys.prefix)
staged_windows = sys.platform == "win32" and prefix.name.lower() == "runtime" and any(
        Path(path).resolve() == prefix.resolve().parent / "openskydive_bridge"
        for path in openskydive_bridge.__path__)
if sys.platform == "win32" and prefix.name.lower() == "runtime":
    # Also check reused staging trees. An old Tauri copy may retain files
    # that were omitted from the new build inputs.
    site = prefix / "Lib/site-packages"
    for module, dist in (("grpc", "grpcio"), ("pandas", "pandas"), ("pymilvus", "pymilvus")):
        if (importlib.machinery.PathFinder.find_spec(module, [str(site)]) is not None
                or os.path.lexists(site / module)
                or any(site.glob(dist + "-*.dist-info")) or os.path.lexists(site / (module + ".libs"))):
            sys.exit(f"Unexpected Windows vector-store dependency: {dist}")

if staged_windows:
    for module in ("running_apps", "voice_models", "x11", "gui_actor_mlx", "doctor",
                   "textedit_save", "shell_ui", "screen_text", "appearance", "color_block", "region_guard",
                   "voice_overlap", "voice_ledger"):
        if importlib.util.find_spec(f"openskydive_bridge.{module}") is not None:
            sys.exit(f"Omitted Windows bridge module found in staging: {module}")

# The first runtime check uses the checkout. Only the final Windows build
# pairs the installed adapters with the Rust library and checks their ABI.
if sys.platform == "win32" and os.environ.get("VAYUN_CHECK_SCREEN_STREAM"):
    from openskydive_bridge import local_words, pixels, same_control, speech_detect, voice_decide, voice_numbers

    bridge = prefix.resolve().parent / "openskydive_bridge"
    for adapter, name in ((pixels, "pixels.py"), (same_control, "same_control.py"),
                          (speech_detect, "speech_detect.py"), (local_words, "local_words.py"),
                          (voice_decide, "voice_decide.py"), (voice_numbers, "voice_numbers.py")):
        if Path(adapter.__file__).resolve() != bridge / name:
            sys.exit(f"The Windows adapter {name} did not load from the staged bridge.")
    pixels.check_native()
    same_control.check_native()
    speech_detect.check_native()
    voice_decide.check_native()
    print("Verified native speech ABI, voice policy, pinned VAD and recognizer libraries.")

problem = runtime_problem(importlib.import_module)
if problem:
    sys.exit(problem)
if sys.platform == "win32" and prefix.name.lower() == "runtime":
    from computer_use import paths

    installed = prefix.resolve() / "Lib/site-packages/computer_use"
    assets = prefix.resolve().parent / "windows-driver"
    driver = assets / "os_adapter/windows/.build/computer-use-driver.exe"
    if (Path(paths.__file__).resolve() != installed / "paths.py"
            or os.path.lexists(installed / "_resources")
            or paths.repository_root() != assets
            or paths.native_driver() != {"command": str(driver), "args": []}):
        sys.exit("The SDK did not select the standalone Vayun Windows driver.")
    print("The SDK resolved the standalone Windows driver.")
print(f"The agent runtime is ready: {sys.prefix}")
# Cloud voice and the Qwen brain (the bridge's live and local-words extras), bundled on Windows and Apple silicon.
VOICE_MODULES = ("websockets", "sherpa_onnx", "numpy", "certifi", "opencc")
if sys.platform == "win32" or (sys.platform == "darwin" and platform.machine() == "arm64"):
    for name in VOICE_MODULES:
        # Windows uses Rust even when the initial runtime check runs
        # against checkout sources before the final adapter is staged.
        if name == "opencc" and sys.platform == "win32" and prefix.name.lower() == "runtime":
            if importlib.util.find_spec("opencc") is not None:
                sys.exit("Retired OpenCC package in the Windows runtime")
            continue
        # The checkout uses the wheel. The package has no Sherpa namespace.
        if name == "sherpa_onnx" and staged_windows:
            if not os.environ.get("VAYUN_CHECK_SCREEN_STREAM"):
                from openskydive_bridge import speech_detect
                speech_detect.check_native()
            if importlib.util.find_spec("sherpa_onnx") is not None:
                sys.exit("Retired Sherpa package in the Windows runtime")
            continue
        try:
            importlib.import_module(name)
        except ImportError as error:
            sys.exit(f"Cloud voice and the Qwen brain need {name}, which does not load: {error}")
    print("Cloud voice and the Qwen brain's packages load (the speech models are downloaded by the user).")

if sys.platform == "darwin" and platform.machine() == "arm64":
    # The local model's MLX backend is in the runtime on Apple silicon (bundle-runtime.sh); the weights are not.
    try:
        # What gui_actor_mlx loads: mlx_vlm.load builds Qwen2-VL and its processor; the prompt cache after it.
        for name in ("mlx_vlm", "mlx_vlm.utils", "mlx_vlm.models.qwen2_vl", "mlx_vlm.models.cache",
                     "openskydive_bridge.gui_actor_mlx"):
            importlib.import_module(name)
        from transformers import AutoProcessor  # noqa: F401  (mlx_vlm.load's processor)
    except ImportError as error:
        sys.exit(f"the local model's MLX backend does not load: {error}")
    print("The local model's MLX backend loads (its weights are downloaded by the user).")

if os.environ.get("VAYUN_CHECK_SCREEN_STREAM") and sys.platform == "win32":
    # In the built Windows app: the bridge runs the helper the app ships beside it, and it runs.
    from openskydive_bridge import screen_stream

    helper = screen_stream.windows_app_helper()
    if not helper.is_file():
        sys.exit(f"the app does not ship the screen stream helper ({helper})")
    if screen_stream.helper_path() != helper:
        sys.exit(f"in the app the bridge would run {screen_stream.helper_path()}, not the app's own helper")
    if screen_stream.offered() is not None:
        sys.exit(f"the bridge does not offer the screen stream: {screen_stream.offered()}")
    subprocess.run([str(helper), "--list-displays"], check=True, capture_output=True, timeout=20)
    print(f"The screen stream helper runs: {helper}")
elif os.environ.get("VAYUN_CHECK_SCREEN_STREAM") and sys.platform.startswith("linux"):
    # In the built Linux package: the bridge runs the helper the package ships beside it, and it runs (on the X
    # server the build runs under: xvfb-run in CI).
    from openskydive_bridge import screen_stream

    helper = screen_stream.linux_app_helper()
    if not helper.is_file() or not os.access(helper, os.X_OK):
        sys.exit(f"the package does not ship the screen stream helper, or not as a program ({helper})")
    if screen_stream.helper_path() != helper:
        sys.exit(f"in the package the bridge would run {screen_stream.helper_path()}, not the package's own helper")
    if screen_stream.offered() is not None:
        sys.exit(f"the bridge does not offer the screen stream: {screen_stream.offered()}")
    subprocess.run([str(helper), "--list-displays"], check=True, capture_output=True, timeout=20)
    print(f"The screen stream helper runs: {helper}")
elif os.environ.get("VAYUN_CHECK_SCREEN_STREAM"):
    # In the built app: the bridge sees the app's own helper, and it runs. (Not copied to Application Support here:
    # that happens on the user's machine, on first use.)
    from openskydive_bridge import screen_stream

    helper = screen_stream.bundled_helper()
    if helper is None or not os.access(helper, os.X_OK):
        sys.exit(f"the bridge does not see the app's screen stream helper ({helper})")
    if screen_stream.helper_path() != screen_stream.support_helper():
        sys.exit(f"in the app the bridge would run {screen_stream.helper_path()}, not its Application Support copy")
    subprocess.run([str(helper), "--list-displays"], check=True, capture_output=True, timeout=20)
    print(f"The screen stream helper runs: {helper}")
