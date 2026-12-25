import { describe, expect, it } from "vitest";
import { initialState, reduce, type OverlayInput, type OverlayState } from "../src/core/overlayState";
import { activityOf, routeKey, routeShortcut } from "../src/core/shortcutRouter";
import { defaultBindings } from "../src/core/shortcuts";

const state = (inputs: OverlayInput[]): OverlayState => inputs.reduce(reduce, initialState({ micOn: true }));
const started: OverlayInput[] = [{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "Export", at: 0 }];
const working = state([...started, { type: "step", task: "t1", n: 1, title: "x", dry: false }]);
const paused = reduce(working, { type: "paused", task: "t1", reason: "r", resumable: true });
const asked = reduce(working, { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" });
const failed = reduce(working, { type: "failed", task: "t1", reason: "no", detail: "" });

describe("routeShortcut", () => {
  it("uses a mascot review click only to open the active question or pause, even if the panel has focus", () => {
    for (const waiting of [asked, paused]) {
      expect(routeShortcut("review", waiting)).toEqual({ type: "open", remote: true });
      const opened = reduce(waiting, { type: "ui/open" });
      expect(routeShortcut("review", opened)).toEqual({ type: "open", remote: true });
      expect(routeShortcut("toggle", opened)).toEqual({ type: "close" });
    }
    for (const other of [working, failed, initialState()]) expect(routeShortcut("review", other)).toBeNull();
  });

  it("opens the bar from idle", () => {
    expect(routeShortcut("toggle", initialState())).toEqual({ type: "open" });
  });

  it("closes the bar when it is open", () => {
    expect(routeShortcut("toggle", state([{ type: "ui/open" }]))).toEqual({ type: "close" });
  });

  it("opens the panel over the pill while a task runs or after it ends", () => {
    expect(routeShortcut("toggle", working)).toEqual({ type: "open" });
    expect(routeShortcut("toggle", failed)).toEqual({ type: "open" });
  });

  it("collapses the panel back to the pill when it holds the keyboard", () => {
    expect(routeShortcut("toggle", reduce(working, { type: "ui/open" }))).toEqual({ type: "close" });
  });

  it("takes the keyboard when the panel is shown but not focused", () => {
    const shown = [{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "Export", at: 0 }] as OverlayInput[];
    expect(routeShortcut("toggle", shown.reduce(reduce, initialState({ defaultView: "panel" })))).toEqual({ type: "open" });
  });

  it("pauses a working agent and resumes a paused one", () => {
    expect(routeShortcut("pause", working)).toEqual({ type: "pause" });
    expect(routeShortcut("pause", paused)).toEqual({ type: "resume" });
  });

  it("does not try to resume a pause that only the agent can end", () => {
    const waiting = reduce(working, { type: "paused", task: "t1", reason: "Waiting", resumable: false });
    expect(routeShortcut("pause", waiting)).toBeNull();
  });

  it("does not pause when nothing runs", () => {
    expect(routeShortcut("pause", initialState())).toBeNull();
  });

  it("toggles the mic", () => {
    expect(routeShortcut("mic", initialState())).toEqual({ type: "toggleMic" });
  });

  it("starts dictation with the mic key when a task ended in an open panel, then turns the mic off", () => {
    const over = reduce(reduce(working, { type: "ui/open" }), { type: "done", task: "t1", summary: "Saved", steps: 1 });
    expect(routeShortcut("mic", over)).toEqual({ type: "open" });
    expect(routeShortcut("mic", reduce(over, { type: "ui/open" }))).toEqual({ type: "toggleMic" });
    expect(routeShortcut("mic", reduce(over, { type: "ui/toggleMic" }))).toEqual({ type: "toggleMic" });
  });

  it.each([
    ["modeAct", "act"],
    ["modeDry", "dry"],
    ["modeGuide", "guide"],
    ["modeBackground", "background"],
  ] as const)("%s selects %s mode", (action, mode) => {
    expect(routeShortcut(action, initialState())).toEqual({ type: "setMode", mode });
  });

  it("answers a question, and only when one is asked", () => {
    expect(routeShortcut("allow", asked)).toEqual({ type: "answer", allow: true });
    expect(routeShortcut("skip", asked)).toEqual({ type: "answer", allow: false });
    expect(routeShortcut("allow", working)).toBeNull();
  });

  describe("a question sent with a picture", () => {
    const PNG = "data:image/png;base64,iVBORw0KGgo=";
    const ask = (preview: string): OverlayState =>
      reduce(working, { type: "confirm", task: "t1", id: "c2", question: "Click in the area?", allow: "Allow", preview });
    const mac = defaultBindings("mac");

    it.each<[string, OverlayState]>([
      ["before its picture is shown", ask(PNG)],
      ["when the bridge's picture may not be shown", ask("")],
      ["when its picture failed to load", reduce(ask(PNG), { type: "ui/pictureFailed", id: "c2" })],
    ])("cannot be allowed by a key %s, but can be skipped", (_name, asked) => {
      expect(routeShortcut("allow", asked)).toBeNull();
      expect(routeKey("Cmd+Enter", mac, asked)).toBeNull();
      expect(routeShortcut("skip", asked)).toEqual({ type: "answer", allow: false });
    });

    const reviewed = (): OverlayState =>
      [
        { type: "ui/pictureShown", id: "c2" },
        { type: "ui/partSeen", id: "c2", part: "picture" },
        { type: "ui/partSeen", id: "c2", part: "question" },
      ].reduce((state, action) => reduce(state, action as OverlayInput), ask(PNG));

    it("cannot be allowed by a key once its picture is drawn but not yet seen in the panel", () => {
      const drawn = reduce(ask(PNG), { type: "ui/pictureShown", id: "c2" });
      expect(routeShortcut("allow", drawn)).toBeNull();
      const pictureOnly = reduce(drawn, { type: "ui/partSeen", id: "c2", part: "picture" });
      expect(routeKey("Cmd+Enter", mac, pictureOnly)).toBeNull();
    });

    it("can be allowed by a key once its picture is shown and it was seen in the panel", () => {
      const shown = reviewed();
      expect(routeShortcut("allow", shown)).toEqual({ type: "answer", allow: true });
      expect(routeKey("Cmd+Enter", mac, shown)).toEqual({ type: "answer", allow: true });
    });

    it("cannot be allowed by a key once the panel is collapsed, nor after it is opened again until seen anew", () => {
      const collapsed = reduce(reviewed(), { type: "ui/close" });
      expect(collapsed.view).toBe("pill");
      expect(routeShortcut("allow", collapsed)).toBeNull();
      expect(routeKey("Cmd+Enter", mac, collapsed)).toBeNull();
      expect(routeShortcut("skip", collapsed)).toEqual({ type: "answer", allow: false });
      const reopened = reduce(collapsed, { type: "ui/open" });
      expect(reopened.confirm).toMatchObject({ picture: "pending", seen: [] });
      expect(routeKey("Cmd+Enter", mac, reopened)).toBeNull();
      // Even a state that kept "shown" and every part seen cannot be allowed outside the panel.
      const kept = { ...reviewed(), view: "pill" as const };
      expect(routeKey("Cmd+Enter", mac, kept)).toBeNull();
    });
  });

  it("reruns after a failure", () => {
    expect(routeShortcut("rerun", failed)).toEqual({ type: "retry" });
    expect(routeShortcut("rerun", working)).toBeNull();
  });

  it("stops on Esc twice only while a task runs", () => {
    expect(routeShortcut("stop", working)).toEqual({ type: "stop" });
    expect(routeShortcut("stop", initialState())).toBeNull();
  });

  it("opens History and Settings in their window", () => {
    expect(routeShortcut("history", initialState())).toEqual({ type: "toggleDrawer", drawer: "history" });
    expect(routeShortcut("settings", working)).toEqual({ type: "openPane", pane: "models" });
  });
});

describe("routeKey", () => {
  const mac = defaultBindings("mac");

  it("turns a panel key into what it means right now", () => {
    expect(routeKey("Cmd+P", mac, working)).toEqual({ type: "pause" });
    expect(routeKey("Cmd+Enter", mac, asked)).toEqual({ type: "answer", allow: true });
  });

  it("matches keys whatever order the modifiers come in", () => {
    const bindings = { ...mac, pause: "Ctrl+Alt+K" };
    expect(routeKey("Alt+Ctrl+K", bindings, working)).toEqual({ type: "pause" });
  });

  it("means nothing for a panel key whose action does not apply now", () => {
    expect(routeKey("Cmd+Enter", mac, working)).toBeNull();
  });

  it("leaves the global open key to the shell, which already handled it", () => {
    expect(routeKey("Alt+Space", mac, working)).toBeNull();
  });

  it("means nothing for keys no action is bound to", () => {
    expect(routeKey("Cmd+K", mac, working)).toBeNull();
  });
});

describe("activityOf", () => {
  it("is idle, prompt or running", () => {
    expect(activityOf(initialState())).toBe("idle");
    expect(activityOf(state([{ type: "ui/open" }]))).toBe("prompt");
    expect(activityOf(working)).toBe("running");
  });

  it("counts a finished task still on screen as prompt-level, so it can be answered by keys", () => {
    expect(activityOf(failed)).toBe("prompt");
  });
});
