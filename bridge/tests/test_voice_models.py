"""The two local speech models: what is missing, and a download that only a whole, checked file passes."""

import hashlib
import io
import json
import os
import sys
import tarfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from types import SimpleNamespace

import pytest

from openskydive_bridge import voice_models
from openskydive_bridge.local_words import MODEL_DIR, model_dir
from openskydive_bridge.speech_detect import silero_path


def archive(files: dict[str, bytes]) -> bytes:
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w:bz2") as tar:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return raw.getvalue()


ASR = archive({f"{MODEL_DIR}/tokens.txt": b"a 1\n", f"{MODEL_DIR}/encoder.onnx": b"weights"})
VAD = b"silero weights"


class Site:
    """Serves the two files as the release page would, and says what was asked for."""

    def __init__(self) -> None:
        self.files = {voice_models.ASR.url: ASR, voice_models.VAD.url: VAD}
        self.asked: list[str] = []

    def open(self, url: str) -> io.BytesIO:
        self.asked.append(url)
        return io.BytesIO(self.files[url])


@pytest.fixture
def site(monkeypatch, tmp_path) -> Site:
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("USERPROFILE", str(tmp_path))
    monkeypatch.delenv("VAYUN_VOICE_MODEL", raising=False)
    monkeypatch.delenv("VAYUN_VAD_MODEL", raising=False)
    monkeypatch.setattr(voice_models, "PACKAGES", ("json",))
    for name, data in (("ASR", ASR), ("VAD", VAD)):
        pinned = voice_models.Download(getattr(voice_models, name).url, len(data), hashlib.sha256(data).hexdigest())
        monkeypatch.setattr(voice_models, name, pinned)
    return Site()


def test_both_models_are_downloaded_where_cloud_voice_looks_for_them(site):
    seen = []
    voice_models.download(site.open, lambda done, total: seen.append((done, total)))
    assert (model_dir() / "encoder.onnx").read_bytes() == b"weights"
    assert silero_path().read_bytes() == VAD
    total = len(ASR) + len(VAD)
    assert seen[-1] == (total, total)
    assert [done for done, _ in seen] == sorted(done for done, _ in seen)
    assert voice_models.status()["missing_bytes"] == 0


def test_only_the_missing_model_is_downloaded(site):
    path = voice_models.folder() / "silero_vad.onnx"
    path.parent.mkdir(parents=True)
    path.write_bytes(b"already here")
    assert voice_models.status()["missing_bytes"] == len(ASR)
    voice_models.download(site.open, lambda done, total: None)
    assert site.asked == [voice_models.ASR.url]
    assert path.read_bytes() == b"already here"


@pytest.mark.parametrize("name", ["ASR", "VAD"])
@pytest.mark.parametrize("change", [lambda data: data[:-1], lambda data: data + b"x", lambda data: b"y" + data[1:]])
def test_a_cut_long_or_changed_file_is_refused_and_leaves_nothing_behind(site, name, change):
    url = getattr(voice_models, name).url
    site.files[url] = change(site.files[url])
    with pytest.raises(voice_models.Refused, match="not the expected file"):
        voice_models.download(site.open, lambda done, total: None)
    assert (model_dir() if name == "ASR" else silero_path()) is None
    assert not [path for path in voice_models.folder().iterdir() if path.name not in ("download.lock", MODEL_DIR, "silero_vad.onnx")]


def test_a_file_that_goes_on_past_its_size_is_refused(site, monkeypatch):
    monkeypatch.setattr(voice_models, "CHUNK", 1)
    site.files[voice_models.ASR.url] += b"x"
    with pytest.raises(voice_models.Refused):
        voice_models.download(site.open, lambda done, total: None)


def test_the_app_hears_each_line_as_it_is_printed(site, monkeypatch):
    class Pipe(io.StringIO):
        heard = 0

        def flush(self) -> None:
            self.heard = self.getvalue().count("\n")

    pipe = Pipe()
    monkeypatch.setattr("sys.stdout", pipe)
    voice_models.main([], site.open)
    assert pipe.heard == 1


def test_a_file_is_read_from_its_address():
    class Page(BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"weights")

        def log_message(self, *_: object) -> None:
            pass

    with HTTPServer(("127.0.0.1", 0), Page) as server:
        threading.Thread(target=server.handle_request, daemon=True).start()
        with voice_models.open_url(f"http://127.0.0.1:{server.server_port}/") as page:
            assert page.read() == b"weights"


def test_a_download_replaces_a_half_unpacked_model(site):
    half = voice_models.folder() / MODEL_DIR
    half.mkdir(parents=True)
    (half / "encoder.onnx").write_bytes(b"half")
    voice_models.download(site.open, lambda done, total: None)
    assert (model_dir() / "encoder.onnx").read_bytes() == b"weights"


def test_a_download_removes_what_a_killed_one_left_and_nothing_else(site):
    left = voice_models.folder() / f"{voice_models.WORK}abc"
    left.mkdir(parents=True)
    (left / "download").write_bytes(b"cut")
    mine = voice_models.folder() / "mine"
    mine.mkdir()
    voice_models.download(site.open, lambda done, total: None)
    assert sorted(path.name for path in voice_models.folder().iterdir()) == [
        "download.lock", "mine", MODEL_DIR, "silero_vad.onnx"]


def test_a_second_app_leaves_a_running_download_alone(site):
    def second(done: int, total: int) -> None:
        with pytest.raises(voice_models.Refused, match="already downloading"):
            voice_models.download(site.open, lambda done, total: None)

    voice_models.download(site.open, second)
    assert (model_dir() / "encoder.onnx").read_bytes() == b"weights"


def test_on_windows_the_first_byte_is_locked_and_let_go(site, monkeypatch):
    asked = []
    windows = SimpleNamespace(LK_NBLCK="lock", LK_UNLCK="unlock",
                              locking=lambda fd, mode, size: asked.append((mode, os.lseek(fd, 0, os.SEEK_CUR), size)))
    monkeypatch.setitem(sys.modules, "msvcrt", windows)
    voice_models.folder().mkdir(parents=True)
    (voice_models.folder() / "download.lock").write_bytes(b"xx")
    monkeypatch.setattr(voice_models, "sys", SimpleNamespace(platform="win32"))
    with voice_models.only_one():
        assert asked == [("lock", 0, 1)]
    assert asked == [("lock", 0, 1), ("unlock", 0, 1)]


def test_a_leftover_that_cannot_be_removed_does_not_stop_a_download(site):
    voice_models.folder().mkdir(parents=True)
    (voice_models.folder() / f"{voice_models.WORK}file").write_bytes(b"")
    voice_models.download(site.open, lambda done, total: None)
    assert (model_dir() / "encoder.onnx").read_bytes() == b"weights"


def test_a_disk_that_cannot_lock_is_not_called_a_running_download(site, monkeypatch, capsys):
    def no_locks(file):
        raise OSError("locks are not supported")

    monkeypatch.setattr(voice_models, "_hold", no_locks)
    assert voice_models.main(["--download"], site.open) == 1
    assert lines(capsys)[-1] == {"error": "locks are not supported"}


def test_a_folder_of_the_persons_own_without_the_model_is_named_and_never_filled(site, monkeypatch, tmp_path):
    monkeypatch.setenv("VAYUN_VOICE_MODEL", str(tmp_path / "mine"))
    assert "VAYUN_VOICE_MODEL" in voice_models.status()["problem"]
    with pytest.raises(voice_models.Refused, match="VAYUN_VOICE_MODEL"):
        voice_models.download(site.open, lambda done, total: None)
    assert site.asked == []


def test_missing_packages_are_named(site, monkeypatch):
    monkeypatch.setattr(voice_models, "PACKAGES", ("json", "no_such_package_here"))
    assert "no_such_package_here" in voice_models.status()["problem"]
    monkeypatch.setattr(voice_models, "PACKAGES", ("json",))
    assert voice_models.status()["problem"] is None


def lines(capsys) -> list[dict]:
    return [json.loads(line) for line in capsys.readouterr().out.splitlines()]


def test_the_command_prints_the_status_as_one_line(site, capsys):
    assert voice_models.main([], site.open) == 0
    assert lines(capsys) == [voice_models.status()]
    assert site.asked == []


def test_the_command_prints_progress_and_then_how_the_download_ended(site, capsys):
    assert voice_models.main(["--download"], site.open) == 0
    printed = lines(capsys)
    assert printed[-1] == {"ok": True}
    assert printed[-2] == {"done": len(ASR) + len(VAD), "total": len(ASR) + len(VAD)}


def test_the_command_says_why_a_download_failed(site, capsys):
    def offline(url: str) -> io.BytesIO:
        raise OSError("no route to host")

    assert voice_models.main(["--download"], offline) == 1
    assert "no route to host" in lines(capsys)[-1]["error"]


def test_progress_is_said_once_per_percent():
    said = []
    tell = voice_models.each_percent(lambda done, total: said.append(done))
    for done in range(0, 1001):
        tell(done, 1000)
    assert said == list(range(0, 1001, 10))
