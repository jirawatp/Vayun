"""Per-task input checks for Drive, in addition to code_check and the normal authorization gate.

Recognizes direct SDK calls and simple method aliases. Only a successful, separate observation
clears the history. Dynamic Python may do more than a static check can see.
"""

import ast
import hashlib
import secrets

from .code_loop import _INPUT_NAMES, may_send_input


_CLICK = {"click", "double_click", "right_click", "tap", "invoke", "perform_action"}
_PRESS = _CLICK | {"begin_drag", "drag"}
_MOVE = {"move", "move_to", "move_and_observe", "hover", "scroll", "drag", "drag_point", "release"}
_KEYS = {"type", "type_text", "paste", "press_key", "hotkey"}
_FOCUS = _PRESS | {"focus", "activate", "open_menu", "close_window", "close", "reopen", "release", "press_key", "hotkey"}
_INPUT = frozenset(_INPUT_NAMES) | _CLICK | _MOVE | _KEYS | _FOCUS
_LOOP = (ast.While, ast.For, ast.ListComp, ast.DictComp, ast.SetComp, ast.GeneratorExp)
_SPLIT = "Not run: send one input per act call. Use observe to check the result before continuing."
_UNKNOWN = "Not run: the previous result is uncertain. Use observe to check what happened before acting."


def observation_target(code: str) -> str | None:
    """Standalone MCP observations and run_plan's complete app tree. Empty means the desktop."""
    try:
        expression = ast.parse(code.strip(), mode="eval").body
    except (SyntaxError, ValueError, RecursionError):
        return None
    match expression:
        case ast.Call(func=ast.Attribute(value=ast.Call(
            func=ast.Attribute(value=ast.Name(id="computer"), attr="app"),
            args=[ast.Constant(value=str(app))], keywords=[]), attr="read"), args=[],
            keywords=[ast.keyword(arg="view", value=ast.Constant(value="tree")),
                      ast.keyword(arg="full", value=ast.Constant(value=True))]) if app.strip():
            return app.casefold()
        case ast.Call(func=ast.Attribute(value=receiver, attr="read"), args=[],
                      keywords=[] | [ast.keyword(arg="full", value=ast.Constant(value=True))]):
            match receiver:
                case ast.Name(id="computer"):
                    return ""
                case ast.Call(func=ast.Attribute(value=ast.Name(id="computer"), attr="app"),
                              args=[ast.Constant(value=str(app))], keywords=[]) if app.strip():
                    return app.casefold()
    return None


def is_observation(code: str) -> bool:
    return observation_target(code) is not None


def full_observation(code: str) -> str:
    """Request a complete result from the very same read. Keep the exact app name and view."""
    if not is_observation(code):
        raise ValueError("A standalone observation is required.")
    read = ast.parse(code.strip(), mode="eval").body
    if read.keywords:  # The only admitted keyword form is already a full tree.
        return code
    return f"{ast.unparse(read.func)}(full=True)"


def _inputs(tree: ast.Module) -> list[tuple[str, ast.Call]]:
    """Preserve separate inputs in one block, including calls through a bound SDK method."""
    aliases = {
        target.id: node.value.attr
        for node in ast.walk(tree) if isinstance(node, ast.Assign)
        and isinstance(node.value, ast.Attribute) and node.value.attr in _INPUT
        for target in node.targets if isinstance(target, ast.Name)
    }
    found = []
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call):
            continue
        if isinstance(node.func, ast.Attribute) and node.func.attr in _INPUT:
            found.append((node.func.attr, node))
        elif isinstance(node.func, ast.Name) and node.func.id in aliases:
            found.append((aliases[node.func.id], node))
    return found


def may_drive_input(code: str) -> bool:
    """Retain all existing interruption checks and cover Drive's additional method names."""
    try:
        return may_send_input(code) or bool(_inputs(ast.parse(code.strip())))
    except (SyntaxError, ValueError, RecursionError):
        return True


def _repeated(tree: ast.Module, action: ast.Call) -> bool:
    """A single action inside a helper may still be called twice or reached from a loop."""
    parents = {}
    calls: dict[str, list[ast.Call]] = {}
    for node in ast.walk(tree):
        for child in ast.iter_child_nodes(node):
            parents[child] = node
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name):
            calls.setdefault(node.func.id, []).append(node)
    seen = set()
    cursor = action
    while cursor in parents:
        cursor = parents[cursor]
        if isinstance(cursor, _LOOP) or isinstance(cursor, ast.Lambda):
            return True
        if isinstance(cursor, ast.FunctionDef):
            direct = calls.get(cursor.name, [])
            if len(direct) != 1 or cursor in seen:
                return True
            seen.add(cursor)
            cursor = direct[0]
    return False


def _direct_element(call: ast.Call) -> bool:
    match call.func:
        case ast.Attribute(value=ast.Call(func=ast.Attribute(attr="element"))):
            return True
    return False


def _named_app(tree: ast.Module) -> str:
    names = set()
    for node in ast.walk(tree):
        match node:
            case ast.Call(func=ast.Attribute(value=ast.Name(id="computer"), attr="app"),
                          args=[ast.Constant(value=str(app))], keywords=[]):
                names.add(app.casefold())
    return names.pop() if len(names) == 1 else ""


class DriveInput:
    """Keep only task-local fingerprints and whether a previous action can have changed the target."""

    def __init__(self) -> None:
        self._salt = secrets.token_bytes(16)
        self._sent: dict[bytes, bytes] = {}
        self._moved: set[bytes] = set()
        self._focus_changed: set[bytes] = set()
        self._last = b""
        self._uncertain: bytes | None = None

    def observed(self, target: str = "") -> None:
        """Desktop reads cover every app. An app read cannot verify input to a different named app."""
        if not target:
            self._sent.clear()
            self._moved.clear()
            self._focus_changed.clear()
            self._uncertain = None
        else:
            covered = {b"", self._digest(target.casefold())}
            self._sent = {action: app for action, app in self._sent.items() if app not in covered}
            self._moved.difference_update(covered)
            self._focus_changed.difference_update(covered)
            if self._uncertain in covered:
                self._uncertain = None

    def uncertain(self) -> None:
        if self._uncertain is None:
            self._uncertain = self._last

    @property
    def needs_observation(self) -> bool:
        return self._uncertain is not None

    def _digest(self, value: str) -> bytes:
        return hashlib.blake2b(value.encode("utf8", "surrogatepass"), salt=self._salt, digest_size=16).digest()

    def refusal(self, code: str, *, individual: bool = False) -> str | None:
        if self._uncertain is not None:
            return None if is_observation(code) else _UNKNOWN
        try:
            tree = ast.parse(code.strip())
            actions = _inputs(tree)
            if not actions:
                return None
            method, call = actions[0]
            if len(actions) > 1 or _repeated(tree, call):
                return _SPLIT
            # ast.dump omits whitespace, comments and source positions.
            if self._digest(ast.dump(tree)) in self._sent and not individual:
                return "Not run: this input was already sent. Use observe to check its effect before repeating it."
            if self._moved and method in _PRESS:
                return "Not run: the pointer or screen moved. Use observe to check the target before pressing."
            if self._focus_changed and method in _KEYS and not _direct_element(call):
                return "Not run: focus may have changed. Use observe to check where the keys will go."
        except (SyntaxError, ValueError, RecursionError):
            return "Not run: could not check this step. Send a single, valid input or use observe."
        return None

    def dispatched(self, code: str) -> None:
        """Called only at dispatch. An authorization refusal must leave no record of input."""
        self._last = b""
        try:
            tree = ast.parse(code.strip())
            actions = _inputs(tree)
            if actions:
                method, _ = actions[0]
                if app := _named_app(tree):
                    self._last = self._digest(app)
                self._sent[self._digest(ast.dump(tree))] = self._last
                if method in _MOVE:
                    self._moved.add(self._last)
                if method in _FOCUS:
                    self._focus_changed.add(self._last)
        except (SyntaxError, ValueError, RecursionError):
            self.uncertain()
