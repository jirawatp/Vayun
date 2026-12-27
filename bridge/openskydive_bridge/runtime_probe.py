"""Check that the installed agent loads and report its optional local tools.

The desktop owns provider configuration and model requests. This module also
serves the existing checkout doctor and build-time runtime checks.
"""

import importlib
import json
import os
import pkgutil
import sys
from contextlib import redirect_stderr, redirect_stdout
from types import ModuleType
from typing import Callable, Mapping, TextIO

Importer = Callable[[str], ModuleType]

# Loaded first and configured as real_agent.send_openjiuwen_logs_to_root does: otherwise the modules below
# make openJiuwen write ./logs files.
LOG_CONFIG = "openjiuwen.core.common.logging.log_config"
# The code the app runs, walked module by module: a package such as computer_use_agent resolves what it exports
# only when asked, so importing it alone proves nothing. Of computer_use_native_tools the app loads only .native;
# its other modules are build-time tools that import packages the runtime does not carry.
WALKED = (
    "openskydive_bridge", "computer_use_agent", "computer_use_mcp", "computer_use", "computer_use_native_tools.native",
)
# Packages inside the walked ones that Vayun's own code does not import, left out of the walk with everything
# below them. computer_use.devices holds optional phone adapters, each needing a package installed on its own
# (harmony_phone needs openjiuwen-computeruse-harmonyos), which the installers do not carry. The driver's tool
# description tells the model how to import harmony_phone; without that package it gets the adapter's own error.
# Re-check this folder when the driver ref (scripts/computer-use.ref) changes.
NOT_WALKED = ("computer_use.devices",)
# A package's __main__ is its program: importing computer_use_mcp.__main__ starts the MCP server on stdin.
ENTRY_POINT = "__main__"
# Packages that code on an agent turn's path imports only inside a function, so the walk never loads them:
# - anthropic: openJiuwen's Anthropic client, which provider anthropic uses (model_config.ANTHROPIC_CLIENT).
# - httpcore: httpx imports it when it builds a client, for every provider.
# - trafilatura: openJiuwen's context engine imports it by name in a try when it compresses HTML; without it the
#   compression is skipped and nothing fails.
CALL_TIME_PACKAGES = ("anthropic", "httpcore", "trafilatura")
# What the jiuwen agent, the default, takes from openJiuwen when it builds (jiuwen_agent.JiuwenAgent._build), each
# a module and a name in it. openjiuwen is not walked, and the installers take its newest release, so a release that
# moved or renamed one of these would pass the walk and fail every task; each is loaded and looked up here.
# tests/test_doctor.py keeps this list in step with _build's imports.
JIUWEN_BUILD = (
    ("openjiuwen.core.context_engine.schema.config", "ContextEngineConfig"),
    ("openjiuwen.core.single_agent", "AgentCard"),
    ("openjiuwen.harness", "DeepAgent"),
    ("openjiuwen.harness.factory", "apply_deep_agent_parts"),
    ("openjiuwen.harness.factory", "resolve_deep_agent_parts"),
)
# The class gemini_client.GeminiOpenAIClient extends and the methods it overrides. A release that renamed one would
# leave Google's thought signatures unsent, and Google would refuse every Gemini task after its first tool call.
# tests/test_doctor.py keeps this list in step with the client.
GEMINI_BASE = ("openjiuwen.core.foundation.llm", "OpenAIModelClient")
GEMINI_OVERRIDES = ("_parse_response", "_parse_stream_chunk", "_build_request_params")


def runtime_problem(load: Importer) -> str | None:
    """Why this Python cannot run the agent, or None; sends openJiuwen's logs to the root logger first."""
    try:
        from .real_agent import OPENJIUWEN_LOGS

        load(LOG_CONFIG).configure_log_config(OPENJIUWEN_LOGS)
    # Without it the walk would make openJiuwen write ./logs files, so the walk does not run.
    except Exception as error:
        return _describe({LOG_CONFIG: _error_text(error)})
    failures = import_failures(WALKED, load)
    for package in CALL_TIME_PACKAGES:
        _load(package, load, failures)
    for module_name, name in JIUWEN_BUILD:
        module = _load(module_name, load, failures)
        if module is not None and not hasattr(module, name):
            failures[f"{module_name}.{name}"] = f"ImportError: cannot import name '{name}' from '{module_name}'"
    _check_gemini_base(load, failures)
    if failures:
        return _describe(failures)
    reason = load("computer_use.paths").installed_backend_unavailable_reason()
    return f"The agent's native helper is not usable: {reason}" if reason else None


def _check_gemini_base(load: Importer, failures: dict[str, str]) -> None:
    module_name, class_name = GEMINI_BASE
    module = _load(module_name, load, failures)
    if module is None:
        return
    base = getattr(module, class_name, None)
    if base is None:
        failures[f"{module_name}.{class_name}"] = f"ImportError: cannot import name '{class_name}' from '{module_name}'"
        return
    for method in GEMINI_OVERRIDES:
        if not callable(getattr(base, method, None)):
            failures[f"{module_name}.{class_name}.{method}"] = (
                f"ImportError: openJiuwen's {class_name} has no {method}, which the Gemini client overrides")


def import_failures(packages: tuple[str, ...], load: Importer) -> dict[str, str]:
    """Each module of these packages and their subpackages that does not import, with its error."""
    failures: dict[str, str] = {}
    for package in packages:
        _walk(package, load, failures)
    return failures


def _walk(name: str, load: Importer, failures: dict[str, str]) -> None:
    if name in NOT_WALKED:
        return
    module = _load(name, load, failures)
    # A plain module has no search locations; a package's modules are walked below it. A folder without
    # __init__.py is not listed, so it is not walked.
    folders = module.__spec__.submodule_search_locations if module is not None and module.__spec__ is not None else None
    if not folders:
        return
    for found in pkgutil.iter_modules(folders, f"{name}."):
        if found.name.rpartition(".")[2] != ENTRY_POINT:
            _walk(found.name, load, failures)


def _load(name: str, load: Importer, failures: dict[str, str]) -> ModuleType | None:
    try:
        return load(name)
    # Any error stops the module from loading; it is reported, with its type, not raised.
    except Exception as error:
        failures[name] = _error_text(error)
        return None


def _error_text(error: Exception) -> str:
    return f"{type(error).__name__}: {error}"


def _describe(failures: dict[str, str]) -> str:
    # One line for the --doctor report, the cause first: modules that fail with the same error share it.
    names_by_error: dict[str, list[str]] = {}
    for name, error in failures.items():
        names_by_error.setdefault(error, []).append(name)
    return "; ".join(
        f"{error} (in {names[0]})" if len(names) == 1 else f"{error} (in {len(names)} modules: {', '.join(names)})"
        for error, names in names_by_error.items()
    )


def local_model(env: Mapping[str, str], load: Importer) -> dict | None:
    """``local_status.status`` here, or None when the bridge's own code does not load."""
    try:
        return load("openskydive_bridge.local_status").status(env)
    # Reported as unknown, not raised: the runtime line says what is broken.
    except Exception:
        return None


_LOCAL_SETTINGS = (
    "VAYUN_AGENT", "VAYUN_BACKGROUND_INPUT", "VAYUN_LOCATE", "VAYUN_LOCATE_BACKEND", "VAYUN_LOCATE_DEVICE",
    "VAYUN_LOCATE_WEIGHTS", "HF_HOME", "HF_HUB_CACHE",
)


def _runtime_notice(problem: str) -> str:
    # Third-party import exceptions can contain anything. Keep the detailed
    # diagnostics for the checkout API, but only report known names here.
    if problem.startswith("The agent's native helper is not usable:"):
        return "The agent's native helper is not usable."
    for name in (LOG_CONFIG, *WALKED, *CALL_TIME_PACKAGES, *(module for module, _ in JIUWEN_BUILD), GEMINI_BASE[0]):
        if f"(in {name})" in problem or f"(in {name}." in problem:
            return f"The agent runtime could not load {name}."
    return "The agent runtime could not load all required modules."


def _status(env: Mapping[str, str], load: Importer) -> dict | None:
    # Look up just the local tool switches and cache paths. Do not enumerate
    # the inherited environment to find provider settings or credentials.
    settings = {k: v for k in _LOCAL_SETTINGS if (v := env.get(k)) is not None}
    found = local_model(settings, load)
    flags = ("agent", "locate", "watch_and_click")
    if not isinstance(found, dict) or not all(type(found.get(k)) is bool for k in flags):
        return None
    from .path_redaction import without_paths
    from .redact import Redactor

    scrub = Redactor(()).scrub
    result = {k: found[k] for k in flags}
    for key in ("reason", "stream"):
        value = found.get(key)
        if value is not None:
            if not isinstance(value, str) or len(value) > 4096:
                return None
            if value.startswith(("VAYUN_AGENT=", "VAYUN_LOCATE_BACKEND=")):
                value = f"Invalid selection for {value.partition('=')[0]}."
            # locate_weights may include a documentation link. The desktop
            # supplies its own instructions and never needs a link from Python.
            if "://" in value or "www." in value.lower():
                value = "The local model files or helper could not be verified."
            value = scrub(without_paths(value))
        result[key] = value
    return result


def probe(local_only: bool, env: Mapping[str, str], load: Importer) -> dict:
    if not local_only:
        try:
            problem = runtime_problem(load)
        except (Exception, SystemExit):
            # Discovery, lazy attributes and native helper detection can
            # fail outside the individual imports handled by _load.
            return {"runtime": "The agent runtime could not be checked.", "local_model": None}
        if problem is not None:
            return {"runtime": _runtime_notice(problem), "local_model": None}
    try:
        found = _status(env, load)
    except (Exception, SystemExit):
        found = None
    return {"runtime": None, "local_model": found}


def main(argv: list[str] | None = None, output: TextIO | None = None, load: Importer | None = None) -> int:
    if argv is None:
        argv = sys.argv[1:]
    if argv not in ([], ["--local-status"]):
        return 2
    with open(os.devnull, "w") as sink, redirect_stdout(sink), redirect_stderr(sink):
        report = probe(bool(argv), os.environ, importlib.import_module if load is None else load)
    print(json.dumps({"scope": "local" if argv else "imports", **report}), file=output, flush=True)
    return 0


def _offline(event: str, args: tuple) -> None:
    if event.startswith(("socket.connect", "socket.send", "socket.getaddrinfo", "socket.gethostby", "socket.getnameinfo")):
        raise PermissionError("Runtime checks are offline.")


if __name__ == "__main__":
    # Keep native extensions and their shutdown hooks off the report pipe too.
    with os.fdopen(os.dup(1), "w", encoding="utf-8") as wire, open(os.devnull, "w") as sink:
        os.dup2(sink.fileno(), 1)
        os.dup2(sink.fileno(), 2)
        sys.addaudithook(_offline)
        raise SystemExit(main(sys.argv[1:], wire))
