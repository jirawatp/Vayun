"""A single-task, read-only ceiling on Private mode. Configured by the launcher, never the model."""

import ast
import json
import re
from dataclasses import dataclass

from .scope import OneApp

VARIABLE = "VAYUN_TASK_POLICY"
INVALID = f"Check {VARIABLE}. Use one app, tree or image reads, and a loopback model origin."
BLOCKED = f"{VARIABLE} requires the matching Private app and a keyless model at the chosen local address."
NEW_TASK = f"{VARIABLE} covers one task. Start a fresh bridge for a new task."
_ORIGIN = re.compile(r"https?://(?:localhost|127\.0\.0\.1):([1-9][0-9]{0,4})")
_SHARES = {"tree": "accessibility text", "image": "screenshots"}


def _unique(pairs: list[tuple]) -> dict:
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError(INVALID)
    return fields


@dataclass(frozen=True)
class TaskPolicy(OneApp):
    actions: frozenset[str]
    model_origin: str

    @classmethod
    def parse(cls, raw: str) -> "TaskPolicy":
        try:
            fields = json.loads(raw, object_pairs_hook=_unique)
        except (ValueError, RecursionError):
            raise ValueError(INVALID) from None
        if not isinstance(fields, dict) or fields.keys() != {"app", "actions", "model_origin"}:
            raise ValueError(INVALID)
        name, actions, origin = fields["app"], fields["actions"], fields["model_origin"]
        if not isinstance(name, str) or not 1 <= len(name) <= 100 or name != name.strip() or not name.isprintable():
            raise ValueError(INVALID)
        if not isinstance(actions, list) or not actions or not all(a in ("tree", "image") for a in actions):
            raise ValueError(INVALID)
        match = _ORIGIN.fullmatch(origin) if isinstance(origin, str) else None
        if not match or int(match[1]) > 65535:
            raise ValueError(INVALID)
        return cls(name, frozenset(actions), origin)

    def _view(self, code: str) -> str | None:
        """Only one expression with a literal app and view. No saved handles, variables or extra code."""
        try:
            expression = ast.parse(code, mode="eval").body
        except (SyntaxError, ValueError, RecursionError):
            return None
        match expression:
            case ast.Call(func=ast.Attribute(value=app, attr="read"), args=[],
                          keywords=[ast.keyword(arg="view", value=ast.Constant(value=str(view)))]):
                if self._binds_app(app) and view in self.actions:
                    return view
        return None

    def refusal(self, code: str) -> str | None:
        if self._view(code) is None:
            return "Not run: the task policy allows only the listed app reads, one at a time."
        return super().refusal(code)

    def approval_title(self, code: str) -> str:
        view = self._view(code)
        if view is None:
            raise ValueError("No permitted read to approve")
        return f"Share {self.name} {_SHARES[view]} with the model at {self.model_origin}"

    def instructions(self, request: str) -> str:
        calls = " or ".join(f'computer.app({json.dumps(self.name, ensure_ascii=False)}).read(view="{action}")'
                            for action in sorted(self.actions))
        return (f"Read-only task. The only permitted calls are {calls}. Use one exact expression per tool call. "
                "Stop if refused or if the task needs more access.\n\n" + super().instructions(request))
