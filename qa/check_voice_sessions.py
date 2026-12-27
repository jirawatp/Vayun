"""Exercise offline session tests against the Windows release adapters.

Use the isolated development interpreter with -I -B under the Windows test
job. Pass --checkout for the reference implementation. The product
Python environment does not include pytest.
"""
import os
from pathlib import Path
import socket
import sys
import tempfile
from weakref import WeakSet

ROOT = Path(__file__).resolve().parents[1]
BRIDGE = ROOT / "src-tauri/target/release/bridge"
TESTS = ROOT / "bridge/tests"


_servers = WeakSet()


def offline(event, args):
    # Both Windows asyncio's wake-up socket and the fake provider in the
    # one-session tests allocate local ephemeral ports. Only allow connects
    # back to sockets that this process still owns and is listening on.
    if event in {"socket.bind", "socket.connect"}:
        sock, address = args
        if sock.family in {socket.AF_INET, socket.AF_INET6} and address[0] in {"127.0.0.1", "::1"}:
            if event == "socket.bind" and address[1] == 0:
                _servers.add(sock)
                return
            if event == "socket.connect":
                for server in list(_servers):
                    try:
                        if (server.getsockname()[:2] == address[:2]
                                and server.getsockopt(socket.SOL_SOCKET, socket.SO_ACCEPTCONN)):
                            return
                    except OSError:
                        continue
    if event in {"socket.connect", "socket.bind", "socket.getaddrinfo", "subprocess.Popen", "os.system", "os.spawn"}:
        raise RuntimeError(f"Unexpected I/O in voice test ({event})")


def main():
    flags = sys.flags
    if sys.platform != "win32" or not (flags.isolated and flags.dont_write_bytecode and not flags.optimize):
        sys.exit("Use the guarded Windows test Python with -I -B")
    if sys.argv[1:] not in ([], ["--checkout"]):
        sys.exit("Expected no arguments or --checkout")
    reference = bool(sys.argv[1:])
    root = ROOT / "bridge" if reference else BRIDGE
    for key in tuple(os.environ):
        if key.endswith(("_KEY", "_TOKEN", "_SECRET", "_PASSWORD")):
            del os.environ[key]
    os.environ.update(PYTEST_DISABLE_PLUGIN_AUTOLOAD="1", VAYUN_LOCATE="off", VAYUN_LIVE="0", OPENSKYDIVE_LIVE="0")
    with tempfile.TemporaryDirectory(dir=ROOT / "build") as temp:
        os.environ.update(VAYUN_HOME=temp, VAYUN_VOICE_MODEL=temp + "/absent", VAYUN_VAD_MODEL=temp + "/absent")
        sys.addaudithook(offline)
        import pytest

        sys.path.insert(0, str(root))
        from openskydive_bridge import speech_detect, local_words, voice_decide, voice_numbers, live_voice
        for module in (speech_detect, local_words, voice_decide, voice_numbers, live_voice):
            assert Path(module.__file__).resolve().parent == root / "openskydive_bridge"
        patterns = ("test_voice_*.py", "test_live_voice*.py", "test_local_words.py",
                    "test_gpt_live_preview.py", "test_early_speech.py")
        assert live_voice.Ledger is speech_detect.Ledger
        if reference:
            assert speech_detect.Overlap.__module__ == "openskydive_bridge.voice_overlap"
            assert live_voice.Ledger.__module__ == "openskydive_bridge.voice_ledger"
            patterns += ("test_speech_detect.py",)  # includes Python-only fake model injection
        else:
            assert voice_decide.NATIVE_WINDOWS and voice_numbers.NATIVE_WINDOWS
            assert speech_detect._native().vayun_speech_abi() == 1
            assert speech_detect.Overlap.__module__ == speech_detect.__name__
            assert live_voice.Ledger.__module__ == speech_detect.__name__
            assert "openskydive_bridge.voice_ledger" not in sys.modules
            speech_detect.check_native()
            voice_decide.check_native()
        files = sorted(str(p) for pattern in patterns for p in TESTS.glob(pattern) if p.name != "test_voice_models.py")
        label = "checkout" if reference else "four packaged Windows adapters"
        print("Using", label, "and", len(files), "offline test modules", flush=True)
        code = pytest.main(["--maxfail=6", "--tb=short", "-p", "pytest_asyncio.plugin", "-p", "no:cacheprovider", "-q", "-m", "not live", *files])
        assert "sherpa_onnx" not in sys.modules
        return code


if __name__ == "__main__":
    sys.exit(main())
