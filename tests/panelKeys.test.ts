import { describe, expect, it } from "vitest";
import type { Intent } from "../src/core/intent";
import { initialState, reduce, type OverlayInput, type OverlayState } from "../src/core/overlayState";
import { defaultBindings, NO_KEY_LABELS } from "../src/core/shortcuts";
import { PanelKeys, previewShortcuts, shellShortcuts, type ShortcutSource } from "../src/ui/panelKeys";

const working = ([
  { type: "ui/open" },
  { type: "ui/submit", task: "t1", text: "Export", at: 0 },
  { type: "step", task: "t1", n: 1, title: "x", dry: false },
] as OverlayInput[]).reduce(reduce, initialState());

class FakeSource implements ShortcutSource {
  platform = "mac" as const;
  bound = defaultBindings("mac");
  hints = true;
  async bindings() {
    return this.bound;
  }
  async showHints() {
    return this.hints;
  }
}

class Overlay {
  handled: Intent[] = [];
  constructor(public current: OverlayState) {}
  handle(intent: Intent) {
    this.handled.push(intent);
  }
}

const press = (code: string, meta: boolean) => {
  let prevented = false;
  return {
    event: { code, metaKey: meta, ctrlKey: false, altKey: false, shiftKey: false, preventDefault: () => void (prevented = true) },
    prevented: () => prevented,
  };
};

describe("PanelKeys", () => {
  it("labels each button's keys as this system writes them", async () => {
    const keys = await PanelKeys.load(new FakeSource());
    expect(keys.labels().pause).toBe("⌘P");
  });

  it("draws no labels when hints are switched off", async () => {
    const source = new FakeSource();
    source.hints = false;
    expect((await PanelKeys.load(source)).labels()).toEqual(NO_KEY_LABELS);
  });

  it("picks up changed bindings and the hints switch on reload", async () => {
    const source = new FakeSource();
    const keys = await PanelKeys.load(source);
    source.bound = { ...source.bound, pause: "Cmd+K" };
    source.hints = false;
    await keys.reload();
    expect(keys.labels()).toEqual(NO_KEY_LABELS);
    source.hints = true;
    await keys.reload();
    expect(keys.labels().pause).toBe("⌘K");
  });

  it("sends what a panel key means now, and keeps the key from the page", async () => {
    const keys = await PanelKeys.load(new FakeSource());
    const overlay = new Overlay(working);
    const { event, prevented } = press("KeyP", true);
    keys.press(event, overlay);
    expect(overlay.handled).toEqual([{ type: "pause" }]);
    expect(prevented()).toBe(true);
  });

  it("lets a key through when it means nothing now", async () => {
    const keys = await PanelKeys.load(new FakeSource());
    const overlay = new Overlay(initialState());
    const { event, prevented } = press("KeyP", true);
    keys.press(event, overlay);
    expect(overlay.handled).toEqual([]);
    expect(prevented()).toBe(false);
  });

  it("ignores a modifier pressed on its own", async () => {
    const keys = await PanelKeys.load(new FakeSource());
    const overlay = new Overlay(working);
    const { event, prevented } = press("MetaLeft", true);
    keys.press(event, overlay);
    expect(overlay.handled).toEqual([]);
    expect(prevented()).toBe(false);
  });
});

describe("shellShortcuts", () => {
  it("uses the bar's initial hint setting without reading settings twice and refreshes it on reload", async () => {
    const calls: string[] = [];
    const source = await shellShortcuts({
      invoke: async (command: string) => {
        calls.push(command);
        if (command === "platform") return "windows";
        if (command === "get_bindings") return defaultBindings("windows");
        if (command === "get_settings") return { showShortcutHints: true };
        throw new Error("Unexpected command");
      },
    });
    const keys = await PanelKeys.load(source, false);
    expect(calls).toEqual(["platform", "get_bindings"]);
    expect(keys.labels()).toEqual(NO_KEY_LABELS);
    await keys.reload();
    expect(calls).toEqual(["platform", "get_bindings", "get_bindings", "get_settings"]);
    expect(keys.labels().pause).toBe("Ctrl+P");
  });

  it("reads the platform, the bindings and the hints switch from the shell", async () => {
    const calls: string[] = [];
    const answers: Record<string, unknown> = {
      platform: "windows",
      get_bindings: defaultBindings("windows"),
      get_settings: { showShortcutHints: false },
    };
    const source = await shellShortcuts({
      invoke: async (command: string) => {
        calls.push(command);
        return answers[command];
      },
    });
    expect(source.platform).toBe("windows");
    expect((await source.bindings()).pause).toBe("Ctrl+P");
    expect(await source.showHints()).toBe(false);
    expect(calls).toEqual(["platform", "get_bindings", "get_settings"]);
  });
});

describe("previewShortcuts", () => {
  it("uses the Mac defaults with hints on, for the browser preview", async () => {
    const source = previewShortcuts();
    expect(source.platform).toBe("mac");
    expect(await source.bindings()).toEqual(defaultBindings("mac"));
    expect(await source.showHints()).toBe(true);
  });
});
