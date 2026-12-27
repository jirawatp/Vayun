"""Offline runtime checks using synthetic imports and a synthetic local tool status."""

import io
import json
import os
import sys
from pathlib import Path
from types import ModuleType, SimpleNamespace

import pytest

from openskydive_bridge import doctor, runtime_probe as probe

STATUS = {"agent": True, "locate": False, "watch_and_click": False, "reason": "not installed", "stream": None}


@pytest.fixture(autouse=True)
def isolated(monkeypatch):
    inspected = []

    class LocalOnly:
        def get(self, key):
            inspected.append(key)
            return {"VAYUN_LOCATE": "off", "VAYUN_BACKGROUND_INPUT": "1"}.get(key)

    monkeypatch.setattr(probe, "os", SimpleNamespace(environ=LocalOnly(), devnull=os.devnull))
    monkeypatch.setattr(Path, "home", staticmethod(lambda: Path("C:/Users/Example")))
    yield
    assert set(inspected) <= {
        "VAYUN_AGENT", "VAYUN_LOCATE", "VAYUN_LOCATE_BACKEND", "VAYUN_LOCATE_DEVICE", "VAYUN_LOCATE_WEIGHTS",
        "VAYUN_BACKGROUND_INPUT", "HF_HOME", "HF_HUB_CACHE",
    }


def runtime(calls, *, status=STATUS, broken=None, reason=None):
    modules = {}
    for module, name in probe.JIUWEN_BUILD:
        setattr(modules.setdefault(module, ModuleType(module)), name, object())
    module, client = probe.GEMINI_BASE
    base = type(client, (), {method: lambda self: None for method in probe.GEMINI_OVERRIDES})
    setattr(modules.setdefault(module, ModuleType(module)), client, base)
    modules[probe.LOG_CONFIG] = SimpleNamespace(configure_log_config=lambda config: calls.append("configured"))

    def helper():
        calls.append("helper")
        return reason

    def local(env):
        assert env == {"VAYUN_LOCATE": "off", "VAYUN_BACKGROUND_INPUT": "1"}
        return status

    modules["computer_use.paths"] = SimpleNamespace(installed_backend_unavailable_reason=helper)
    modules["openskydive_bridge.local_status"] = SimpleNamespace(status=local)

    def load(name):
        calls.append(name)
        print("untrusted import output")
        print("untrusted warning", file=sys.stderr)
        if name == broken:
            raise ImportError("private details from an imported library")
        return modules.get(name, ModuleType(name))

    return load


def run(args, load):
    output = io.StringIO()
    assert probe.main(args, output, load) == 0
    [line] = output.getvalue().splitlines()
    result = json.loads(line)
    assert set(result) == {"scope", "runtime", "local_model"}
    assert result["scope"] == ("local" if args else "imports")
    return result


def test_full_check_walks_imports_and_helper_before_local_tools(capsys):
    calls = []
    report = run([], runtime(calls))
    assert report == {"scope": "imports", "runtime": None, "local_model": STATUS}
    assert calls[:2] == [probe.LOG_CONFIG, "configured"]
    assert set(probe.WALKED + probe.CALL_TIME_PACKAGES) <= set(calls)
    assert {module for module, _ in probe.JIUWEN_BUILD} | {probe.GEMINI_BASE[0]} <= set(calls)
    assert calls[-2:] == ["helper", "openskydive_bridge.local_status"]
    assert capsys.readouterr() == ("", "")


def test_old_doctor_keeps_the_same_diagnostic_api():
    for name in ("Importer", "WALKED", "CALL_TIME_PACKAGES", "JIUWEN_BUILD", "GEMINI_BASE", "GEMINI_OVERRIDES",
                 "LOG_CONFIG", "import_failures", "runtime_problem", "local_model"):
        assert getattr(doctor, name) is getattr(probe, name)


def test_settings_uses_only_local_status_with_no_extra_output(capsys, monkeypatch):
    calls = []
    monkeypatch.setattr(sys, "argv", ["runtime_probe", "--local-status"])
    assert probe.main(load=runtime(calls)) == 0
    output = capsys.readouterr()
    assert output.err == ""
    [line] = output.out.splitlines()
    assert json.loads(line) == {"scope": "local", "runtime": None, "local_model": STATUS}
    assert calls == ["openskydive_bridge.local_status"]


@pytest.mark.parametrize("args", [["--ping"], ["--help"], ["--local"], ["--local-status", "--ping"], ["extra"]])
def test_invalid_arguments_do_not_start_even_a_local_check(args, capsys):
    calls = []
    assert probe.main(args, load=runtime(calls)) == 2
    assert calls == []
    assert capsys.readouterr() == ("", "")


@pytest.mark.parametrize("broken", [probe.LOG_CONFIG, "anthropic", "computer_use.paths", "computer_use_agent"])
def test_missing_import_or_helper_cannot_pass_or_expose_an_exception(broken):
    calls = []
    report = run([], runtime(calls, broken=broken))
    assert report["runtime"] and report["local_model"] is None
    assert "private details" not in json.dumps(report)
    assert "openskydive_bridge.local_status" not in calls
    if broken == probe.LOG_CONFIG:
        assert calls == [probe.LOG_CONFIG]


def test_helper_failure_is_not_an_import_success():
    report = run([], runtime([], reason="private details from the helper"))
    assert "helper" in report["runtime"] and "private details" not in report["runtime"]
    assert report["local_model"] is None


@pytest.mark.parametrize("args", [[], ["--local-status"]])
def test_failed_local_import_or_malformed_status_stays_unknown(args):
    for load in (runtime([], broken="openskydive_bridge.local_status"), runtime([], status={"agent": True}),
                 runtime([], status={**STATUS, "locate": 1}), runtime([], status={**STATUS, "stream": object()})):
        result = run(args, load)
        assert result["runtime"] is None and result["local_model"] is None


def test_local_diagnostics_do_not_carry_urls_user_paths_or_unknown_fields():
    status = {**STATUS, "reason": "see https://example.invalid/docs", "stream": r"C:\Users\Example\helper",
              "unexpected": "private details"}
    result = run(["--local-status"], runtime([], status=status))
    assert set(result["local_model"]) == set(STATUS)
    for value in ("example.invalid", "://", "Example", "unexpected", "private details"):
        assert value not in json.dumps(result)


def test_module_exit_becomes_a_failed_check_and_no_network_is_permitted():
    def abort(name):
        raise SystemExit("unexpected exit")

    assert run([], abort)["runtime"]
    assert run(["--local-status"], abort)["local_model"] is None
    for event in ("socket.connect", "socket.getaddrinfo", "socket.sendto"):
        with pytest.raises(PermissionError):
            probe._offline(event, ())
