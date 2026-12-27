import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { HANDS_BUSY, initialState, reduce, type OverlayInput, type OverlayState } from "../src/core/overlayState";
import { defaultBindings, keyLabels, NO_KEY_LABELS, type KeyLabels } from "../src/core/shortcuts";
import { routeKey, routeShortcut } from "../src/core/shortcutRouter";
import type { HistoryItem } from "../src/settings/api";
import { createView, LOOK_AGAIN_MS, PAGE_SEEING, SEEN_AFTER_MS, SPEAKING_HOLD, VOICE_PAUSE, type Intent, type Seeing } from "../src/ui/view";

let root: HTMLElement;
let intents: Intent[];
let show: (state: OverlayState) => void;

const MIC_OFF = "Type what to do (mic is off, click the mic to turn it on)";
new Date(0).toLocaleString(); // The first call loads the locale's data: on a slow Windows runner that is longer than a test may take.

const state = (inputs: OverlayInput[]): OverlayState => inputs.reduce(reduce, initialState({ micOn: true }));
const started: OverlayInput[] = [
  { type: "ui/open" },
  { type: "ui/submit", task: "t1", text: "Export this report", at: 0 },
];
const text = (selector: string): string => root.querySelector(selector)?.textContent?.trim() ?? "";
const noHistory = async (): Promise<HistoryItem[]> => [];
const button = (name: string): HTMLButtonElement => {
  const found = [...root.querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === name || b.getAttribute("aria-label") === name,
  );
  if (found === undefined) throw new Error(`no button named ${name}`);
  return found;
};

beforeEach(() => {
  document.body.innerHTML = '<div id="root"></div>';
  root = document.getElementById("root") as HTMLElement;
  intents = [];
  show = createView(root, (intent) => intents.push(intent), () => NO_KEY_LABELS, true, noHistory);
});

describe("idle", () => {
  it("draws nothing but marks the phase", () => {
    show(initialState());
    expect(root.dataset["phase"]).toBe("idle");
    expect(root.querySelector("[data-part]")).toBeNull();
  });
});

describe("prompt", () => {
  beforeEach(() => show(state([{ type: "ui/open" }])));

  it("invites speech or typing while the mic is on", () => {
    expect(root.querySelector("textarea")?.placeholder).toBe("Say or type what to do");
  });

  it("says the mic is off when it is", () => {
    show(state([{ type: "ui/open" }, { type: "ui/toggleMic" }]));
    expect(root.querySelector("textarea")?.placeholder).toBe(MIC_OFF);
  });

  it("says the mic is off in the same words whatever the mic shortcut is", () => {
    const rebound = keyLabels({ ...defaultBindings("windows"), mic: "Ctrl+Shift+M" }, "windows");
    createView(root, () => {}, () => rebound, true, noHistory)(state([{ type: "ui/open" }, { type: "ui/toggleMic" }]));
    expect(root.querySelector("textarea")?.placeholder).toBe(MIC_OFF);
  });

  it.each([{ isComposing: true }, { keyCode: 229 }])("leaves Enter to the input method while it composes: %o", (composing) => {
    show(state([{ type: "ui/open" }]));
    const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...composing });
    root.querySelector("[data-part=input]")!.dispatchEvent(enter);
    expect(intents).toEqual([]);
    expect(enter.defaultPrevented).toBe(false);
  });

  it("submits the typed text on Enter", () => {
    const input = root.querySelector("textarea") as HTMLTextAreaElement;
    input.value = "Export this report";
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(intents).toEqual([{ type: "submit", text: "Export this report" }]);
  });

  it("submits the typed text from the Run button", () => {
    (root.querySelector("textarea") as HTMLTextAreaElement).value = "Sort it";
    button("Run").click();
    expect(intents).toEqual([{ type: "submit", text: "Sort it" }]);
  });

  it("closes on Escape", () => {
    root.querySelector("textarea")?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(intents).toEqual([{ type: "close" }]);
  });

  it("toggles the mic from its button and reports whether it is on", () => {
    expect(button("Microphone").getAttribute("aria-pressed")).toBe("true");
    expect(button("Microphone").disabled).toBe(false);
    expect(button("Microphone").title).toBe("");
    button("Microphone").click();
    expect(intents).toEqual([{ type: "toggleMic" }]);
  });

  it("marks the current mode and offers the others", () => {
    expect(button("Act").getAttribute("aria-pressed")).toBe("true");
    button("Guide").click();
    button("Background").click();
    expect(intents).toEqual([{ type: "setMode", mode: "guide" }, { type: "setMode", mode: "background" }]);
  });

  it("offers the modes in order: Act, Background, Dry run, Guide", () => {
    const modes = root.querySelectorAll("[aria-label=Mode] button");
    expect([...modes].map((b) => b.firstChild?.textContent?.trim())).toEqual(["Act", "Background", "Dry run", "Guide"]);
  });

  it.each([
    ["act", "It clicks and types for you, with the app in front."],
    ["background", "It clicks and types for you, without bringing the app to the front."],
    ["dry", "It plans every step and shows them, but touches nothing."],
    ["guide", "It points at where to click, and you do the clicking."],
  ] as const)("explains %s mode under the mode buttons", (mode, hint) => {
    show(state([{ type: "ui/open" }, { type: "ui/setMode", mode }]));
    expect(text("[data-part=mode-hint]")).toBe(hint);
  });

  it("shows heard words in the input", () => {
    show(state([{ type: "ui/open" }, { type: "heard", task: "", text: "export this", final: false }]));
    expect((root.querySelector("textarea") as HTMLTextAreaElement).value).toBe("export this");
  });

  it("keeps what was typed when an unrelated update arrives", () => {
    show(state([{ type: "ui/open" }, { type: "ui/typed", text: "half typed" }, { type: "ui/toggleMic" }]));
    expect((root.querySelector("textarea") as HTMLTextAreaElement).value).toBe("half typed");
  });
});

describe("running", () => {
  it("shows what it was asked while it thinks, with a way to stop", () => {
    show(state(started));
    expect(text("[data-part=title]")).toBe("Thinking: Export this report");
    button("Stop").click();
    expect(intents).toEqual([{ type: "stop" }]);
  });

  it("shows the step, its number and the time", () => {
    show(
      state([
        ...started,
        { type: "step", task: "t1", n: 2, title: "Clicking Export", dry: false },
        { type: "ui/tick", at: 3_000 },
      ]),
    );
    expect(text("[data-part=title]")).toBe("Clicking Export");
    expect(text("[data-part=meta]")).toBe("step 2 · 0:03");
  });

  it("offers Pause while working", () => {
    show(state([...started, { type: "step", task: "t1", n: 1, title: "Clicking Export", dry: false }]));
    button("Pause").click();
    expect(intents).toEqual([{ type: "pause" }]);
  });

  it("tags a dry-run step", () => {
    show(state([...started, { type: "step", task: "t1", n: 1, title: "Would click Export", dry: true }]));
    expect(text("[data-part=tag]")).toBe("Dry run");
  });

  it("has no dry-run tag on a real step", () => {
    show(state([...started, { type: "step", task: "t1", n: 1, title: "Clicking Export", dry: false }]));
    expect(root.querySelector("[data-part=tag]")).toBeNull();
  });

  it("shows a title as text, never as markup", () => {
    show(state([...started, { type: "step", task: "t1", n: 1, title: "<img src=x onerror=alert(1)>", dry: false }]));
    expect(root.querySelector("img")).toBeNull();
    expect(text("[data-part=title]")).toBe("<img src=x onerror=alert(1)>");
  });

  it("never lists the steps in the pill", () => {
    show(state([...started, { type: "step", task: "t1", n: 1, title: "Reading the window", dry: false }]));
    expect(root.querySelector("[data-part=steps]")).toBeNull();
  });

  it("opens the panel from its Expand button", () => {
    show(state([...started, { type: "step", task: "t1", n: 1, title: "Reading the window", dry: false }]));
    button("Expand").click();
    expect(intents).toEqual([{ type: "open" }]);
  });

  it("keeps the full title for hovering when it is cut short", () => {
    const long = "Opening the Export dialog in the Ledger app, then choosing PDF and the Q3 range";
    show(state([...started, { type: "step", task: "t1", n: 1, title: long, dry: false }]));
    expect(root.querySelector("[data-part=title]")?.getAttribute("title")).toBe(long);
  });
});

describe("a steady pill, so it does not flicker", () => {
  const step = (n: number, title: string): OverlayInput => ({ type: "step", task: "t1", n, title, dry: false });

  it("keeps the same pill while the clock ticks", () => {
    show(state([...started, step(1, "Reading the window")]));
    const pill = root.querySelector("[data-part=pill]");
    const title = root.querySelector("[data-part=title]");
    show(state([...started, step(1, "Reading the window"), { type: "ui/tick", at: 1_000 }]));
    expect(root.querySelector("[data-part=pill]")).toBe(pill);
    expect(root.querySelector("[data-part=title]")).toBe(title);
  });

  it("keeps the same pill from thinking to working to done", () => {
    show(state(started));
    const pill = root.querySelector("[data-part=pill]");
    show(state([...started, step(1, "Reading the window")]));
    expect(root.querySelector("[data-part=pill]")).toBe(pill);
    show(state([...started, step(1, "Reading the window"), { type: "done", task: "t1", summary: "Saved", steps: 1 }]));
    expect(root.querySelector("[data-part=pill]")).toBe(pill);
  });

  it("changes only the time when the clock ticks", () => {
    show(state([...started, step(1, "Reading the window")]));
    const seen: string[] = [];
    const watcher = new MutationObserver((records) => records.forEach((r) => seen.push((r.target as Element).nodeName ?? "")));
    watcher.observe(root, { subtree: true, childList: true, characterData: true, attributes: true });
    show(state([...started, step(1, "Reading the window"), { type: "ui/tick", at: 1_000 }]));
    const changes = watcher.takeRecords();
    watcher.disconnect();
    expect(changes.length).toBeGreaterThan(0);
    for (const change of changes) {
      const host = change.target.nodeType === Node.TEXT_NODE ? change.target.parentElement : (change.target as Element);
      expect(host?.getAttribute("data-part")).toBe("meta");
    }
  });

  it("shows the first line of a long answer in the pill", () => {
    show(state([...started, { type: "done", task: "t1", summary: "Saved the report.\nIt is on the Desktop.", steps: 1 }]));
    expect(text("[data-part=title]")).toBe("Saved the report.");
  });
});

describe("the panel", () => {
  const step = (n: number, title: string): OverlayInput => ({ type: "step", task: "t1", n, title, dry: false });
  const opened = (inputs: OverlayInput[]): OverlayState => state([...inputs, { type: "ui/open" }]);
  const rows = (): string[] => [...root.querySelectorAll("[data-part=steps] li")].map((li) => li.textContent?.trim() ?? "");

  it("lists every step so far and marks the current one", () => {
    show(opened([...started, step(1, "Reading the window"), step(2, "Clicking Export")]));
    expect(rows()).toEqual(["Reading the window", "Clicking Export"]);
    expect(root.querySelector("[data-part=steps] li:last-child")?.getAttribute("aria-current")).toBe("step");
  });

  it("adds a row for a new step without redrawing the earlier ones", () => {
    show(opened([...started, step(1, "Reading the window")]));
    const first = root.querySelector("[data-part=steps] li");
    show(opened([...started, step(1, "Reading the window"), step(2, "Clicking Export")]));
    expect(root.querySelector("[data-part=steps] li")).toBe(first);
  });

  it("keeps step rows across a collapse but releases them when the task is dismissed", () => {
    const steps = Array.from({ length: 1000 }, (_, i) => step(i + 1, `Step ${i + 1}`));
    const running = opened([...started, ...steps]);
    show(running);
    const list = root.querySelector("[data-part=steps]")!;
    const first = list.firstChild;
    expect(list.childElementCount).toBe(steps.length);
    const collapsed = reduce(running, { type: "ui/close" });
    show(collapsed);
    expect(list.firstChild).toBe(first);
    const done = reduce(collapsed, { type: "done", task: "t1", summary: "Done", steps: steps.length });
    show(done);
    show(reduce(done, { type: "ui/dismiss" }));
    expect(list.childElementCount).toBe(0);
    show(opened([...started, step(1, "Next job")]));
    expect(rows()).toEqual(["Next job"]);
  });

  it("names what was asked, with the time and a way to stop", () => {
    show(opened([...started, step(1, "Reading the window"), { type: "ui/tick", at: 65_000 }]));
    expect(text("[data-part=request]")).toBe("Export this report");
    expect(text("[data-part=elapsed]")).toBe("1:05");
    button("Stop").click();
    expect(intents).toContainEqual({ type: "stop" });
  });

  it("shows the whole answer, every line of it", () => {
    show(opened([...started, { type: "done", task: "t1", summary: "Saved the report.\nIt is on the Desktop.", steps: 1 }]));
    expect(root.querySelector("[data-part=answer]")?.textContent).toBe("Saved the report.\nIt is on the Desktop.");
  });

  it("sends a follow-up typed under the answer", () => {
    show(opened([...started, { type: "done", task: "t1", summary: "Saved", steps: 1 }]));
    const input = root.querySelector("textarea") as HTMLTextAreaElement;
    expect(input.placeholder).toBe("Say or type a follow-up");
    input.value = "Now email it";
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(intents).toEqual([{ type: "submit", text: "Now email it" }]);
  });

  it("keeps the input, and what was typed in it, while the task runs on", () => {
    show(opened([...started, step(1, "Reading the window")]));
    const input = root.querySelector("textarea") as HTMLTextAreaElement;
    show(opened([...started, step(1, "Reading the window"), step(2, "Clicking Export")]));
    expect(root.querySelector("textarea")).toBe(input);
  });

  it("takes a new instruction, not a new request, while a task runs; none while the bar lets clicks through", () => {
    show(opened([...started, step(1, "Reading the window")]));
    expect((root.querySelector("textarea") as HTMLTextAreaElement).disabled).toBe(false);
    // Only the pill shows then, and it takes no typing.
    show(state([...started, step(1, "Reading the window"), { type: "hands", task: "t1", state: "busy", agreement: "a1" }]));
    const input = root.querySelector<HTMLTextAreaElement>("textarea");
    expect(input === null || input.disabled || input.closest("[hidden]") !== null).toBe(true);
  });

  it("shows the earlier turns of the conversation", () => {
    const followed: OverlayInput[] = [
      ...started,
      { type: "done", task: "t1", summary: "Saved it", steps: 1 },
      { type: "ui/open" },
      { type: "ui/submit", task: "t2", text: "Now email it", at: 1 },
    ];
    show(opened(followed));
    const turns = [...root.querySelectorAll("[data-part=turns] li")].map((li) => li.textContent);
    expect(turns).toEqual(["Export this reportSaved it"]);
    expect(text("[data-part=request]")).toBe("Now email it");
  });

  it("asks a question with the action's name on its button", () => {
    show(opened([...started, { type: "confirm", task: "t1", id: "c1", question: "Send this reply to Mara?", allow: "Send" }]));
    expect(text("[data-part=question]")).toBe("Send this reply to Mara?");
    button("Send").click();
    expect(intents).toEqual([{ type: "answer", allow: true }]);
  });

  it("offers only Dismiss once the task is done", () => {
    show(opened([...started, { type: "done", task: "t1", summary: "Saved it", steps: 1 }]));
    const result = [...root.querySelectorAll(".result button")].map((b) => b.getAttribute("aria-label") ?? b.textContent);
    expect(result).toEqual(["Dismiss"]);
  });

  it("makes the allow button the primary one", () => {
    show(opened([...started, { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" }]));
    expect(button("Send").classList.contains("primary")).toBe(true);
    expect(button("Skip").classList.contains("primary")).toBe(false);
  });

  it("shows a failure in full with Retry", () => {
    show(opened([...started, { type: "failed", task: "t1", reason: "Couldn't find Export", detail: "nothing changed" }]));
    expect(text("[data-part=answer]")).toBe("Couldn't find Export");
    expect(text("[data-part=detail]")).toBe("nothing changed");
    button("Retry").click();
    expect(intents).toEqual([{ type: "retry" }]);
  });

  it("collapses to the pill from its button and on Escape", () => {
    show(opened([...started, step(1, "Reading the window")]));
    button("Collapse").click();
    root.querySelector("textarea")?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(intents).toEqual([{ type: "close" }, { type: "close" }]);
  });

  it("goes back to the very same pill when collapsed", () => {
    show(state([...started, step(1, "Reading the window")]));
    const pill = root.querySelector("[data-part=pill]");
    show(opened([...started, step(1, "Reading the window")]));
    expect(root.querySelector("[data-part=pill]")).toBeNull();
    show(state([...started, step(1, "Reading the window"), { type: "ui/open" }, { type: "ui/close" }]));
    expect(root.querySelector("[data-part=pill]")).toBe(pill);
  });
});

describe("your move", () => {
  const working: OverlayInput[] = [...started, { type: "step", task: "t1", n: 1, title: "Typing the reply", dry: false }];

  it("shows why it paused, with Resume and Stop", () => {
    show(state([...working, { type: "paused", task: "t1", reason: "You are using the window the agent needs", resumable: true }]));
    expect(text("[data-part=title]")).toBe("You are using the window the agent needs");
    button("Resume").click();
    button("Stop").click();
    expect(intents).toEqual([{ type: "resume" }, { type: "stop" }]);
  });

  it.each(["mac", "windows", "linux"] as const)("opens from its Expand button while paused, on %s", (platform) => {
    const keys = keyLabels(defaultBindings(platform), platform);
    createView(root, (intent) => intents.push(intent), () => keys, true, noHistory)(
      state([...working, { type: "paused", task: "t1", reason: "Paused", resumable: true }]),
    );
    const names = [...root.querySelectorAll("[data-part=pill] button")].map((b) => b.getAttribute("aria-label") ?? b.firstChild?.textContent);
    expect(names).toEqual(["Expand", "Resume", "Stop"]);
    expect(root.querySelector("[aria-label=Expand] kbd")?.textContent).toBe(keys.toggle);
    button("Expand").click();
    expect(intents).toEqual([{ type: "open" }]);
  });

  it("offers only Stop while the agent waits for you to let go of the mouse, since Resume could not end that wait", () => {
    const waiting: OverlayInput = { type: "paused", task: "t1", reason: "Waiting until you stop using the mouse and keyboard", resumable: false };
    show(state([...working, waiting]));
    expect(text("[data-part=title]")).toBe("Waiting until you stop using the mouse and keyboard");
    expect(() => button("Resume")).toThrow();
    show(state([...working, waiting, { type: "ui/open" }]));
    expect(() => button("Resume")).toThrow();
    expect(() => button("Stop")).not.toThrow();
  });

  it("asks the question and names the action on its button", () => {
    show(state([...working, { type: "confirm", task: "t1", id: "c1", question: "Send this reply to Mara?", allow: "Send" }]));
    expect(text("[data-part=title]")).toBe("Send this reply to Mara?");
    button("Send").click();
    button("Skip").click();
    expect(intents).toEqual([
      { type: "answer", allow: true },
      { type: "answer", allow: false },
    ]);
  });

  it("says what was undone", () => {
    show(state([...working, { type: "undone", task: "t1", summary: "Moved 3 files back to Downloads" }]));
    expect(text("[data-part=title]")).toBe("Moved 3 files back to Downloads");
  });
});

describe("guide", () => {
  const mark = (n: number, title: string): OverlayInput => ({
    type: "guide", task: "t1", n, total: 2, title, shape: "circle", x: 1088, y: 295, w: 116, h: 56, label: `${n} · Click here`,
  });
  const guiding: OverlayInput[] = [...started, mark(1, "Click Export, top right"), mark(2, "Then choose PDF")];

  it("names the pointer and where it is in the sequence", () => {
    show(state(guiding));
    expect(text("[data-part=title]")).toBe("Click Export, top right");
    expect(text("[data-part=meta]")).toBe("Guide · 1 of 2");
  });

  it("offers Next, then Done on the last pointer", () => {
    show(state(guiding));
    button("Next").click();
    show(state([...guiding, { type: "ui/guideNext" }]));
    button("Done").click();
    expect(intents).toEqual([{ type: "guideNext" }, { type: "guideNext" }]);
  });
});

describe("guide steps from a live agent, whose count is not known", () => {
  const live = (n: number, title: string): OverlayInput => ({
    type: "guide", task: "t1", n, total: 0, title, shape: "none", x: 0, y: 0, w: 0, h: 0, label: title,
  });

  it("numbers the step without a total", () => {
    show(state([...started, live(1, "Click Export, top right")]));
    expect(text("[data-part=meta]")).toBe("Guide · step 1");
  });

  it("offers Next while the agent may add more steps", () => {
    show(state([...started, live(1, "Click Export")]));
    expect(() => button("Next")).not.toThrow();
  });

  it("offers Done on the last step once the agent has finished", () => {
    show(state([...started, live(1, "Click Export"), { type: "done", task: "t1", summary: "That's it", steps: 0 }]));
    expect(() => button("Done")).not.toThrow();
  });
});

describe("finished", () => {
  it("shows the result with Follow up and a way to dismiss", () => {
    show(state([...started, { type: "done", task: "t1", summary: "Saved Q3-revenue.pdf to Desktop", steps: 4 }]));
    expect(text("[data-part=title]")).toBe("Saved Q3-revenue.pdf to Desktop");
    button("Follow up").click();
    button("Dismiss").click();
    expect(intents).toEqual([{ type: "open" }, { type: "dismiss" }]);
  });

  it("shows why it failed and what state things are in", () => {
    show(state([...started, { type: "failed", task: "t1", reason: "Couldn't find Export in Ledger", detail: "nothing changed" }]));
    expect(text("[data-part=title]")).toBe("Couldn't find Export in Ledger");
    expect(text("[data-part=meta]")).toBe("nothing changed");
    button("Retry").click();
    expect(intents).toEqual([{ type: "retry" }]);
  });
});

describe("shortcut hints", () => {
  const MAC = keyLabels(defaultBindings("mac"), "mac");
  let labels: KeyLabels;
  const step: OverlayInput = { type: "step", task: "t1", n: 1, title: "Clicking Export", dry: false };
  const working = state([...started, step]);
  const opened = (inputs: OverlayInput[]): OverlayState => state([...inputs, { type: "ui/open" }]);
  /** The key cap on the button whose visible label (or accessible name) is `name`. */
  const hint = (name: string): string => {
    const found = [...root.querySelectorAll("button")].find(
      (b) => b.firstChild?.textContent?.trim() === name || b.getAttribute("aria-label") === name,
    );
    if (found === undefined) throw new Error(`no button named ${name}`);
    return found.querySelector("kbd")?.textContent ?? "";
  };

  beforeEach(() => {
    labels = MAC;
    show = createView(root, (intent) => intents.push(intent), () => labels, true, noHistory);
  });

  it("shows only the keys that work from any app on the pill, which never has the keyboard", () => {
    show(working);
    expect(hint("Expand")).toBe("⌥Space");
    expect(hint("Stop")).toBe("Esc Esc");
    expect(hint("Pause")).toBe("");
  });

  it("shows every key on the focused panel", () => {
    show(opened([...started, step]));
    expect(hint("Pause")).toBe("⌘P");
    expect(hint("Stop")).toBe("Esc Esc");
    expect(hint("Collapse")).toBe("⌥Space");
  });

  it("shows the mode and microphone keys while the panel takes a request", () => {
    show(state([{ type: "ui/open" }]));
    expect([hint("Act"), hint("Background"), hint("Dry run"), hint("Guide")]).toEqual(["⌘1", "⌘2", "⌘3", "⌘4"]);
    expect(hint("Microphone")).toBe("⌘D");
  });

  it("shows the keys that answer a question", () => {
    show(opened([...started, { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" }]));
    expect(hint("Send")).toBe("⌘↩");
    expect(hint("Skip")).toBe("⌘⌫");
  });

  it("shows the run-again key after a failure", () => {
    show(opened([...started, { type: "failed", task: "t1", reason: "no", detail: "" }]));
    expect(hint("Retry")).toBe("⌘R");
  });

  it("opens History and Settings from the panel head, with their keys", () => {
    show(state([{ type: "ui/open" }]));
    expect(hint("History")).toBe("⌘Y");
    expect(hint("Settings")).toBe("⌘,");
    for (const name of ["History", "Settings"]) {
      [...root.querySelectorAll("button")].find((b) => b.firstChild?.textContent === name)?.click();
    }
    expect(intents).toEqual([
      { type: "toggleDrawer", drawer: "history" },
      { type: "openPane", pane: "models" },
    ]);
  });

  it("draws no key caps when hints are switched off", () => {
    labels = NO_KEY_LABELS;
    show(opened([...started, step]));
    expect(root.querySelector("kbd")).toBeNull();
  });

  it("redraws the key caps when the bindings change", () => {
    show(opened([...started, step]));
    labels = { ...MAC, pause: "⌘K" };
    show(opened([...started, step, { type: "ui/tick", at: 1_000 }]));
    expect(hint("Pause")).toBe("⌘K");
  });

  it("keeps a key cap out of the button's accessible name", () => {
    show(opened([...started, step]));
    expect(root.querySelector("kbd")?.getAttribute("aria-hidden")).toBe("true");
  });
});

describe("icon buttons", () => {
  /** What the button draws: whether it has an icon, any text a font would place, and the square icon shape. */
  const drawn = (name: string): [boolean, string, boolean] => [
    button(name).querySelector("svg") !== null,
    button(name).textContent ?? "",
    button(name).classList.contains("icon"),
  ];

  it("draws Expand on the pill as an icon, not a font character", () => {
    show(state([...started, { type: "step", task: "t1", n: 1, title: "Clicking Export", dry: false }]));
    expect(drawn("Expand")).toEqual([true, "", true]);
  });

  it("draws Collapse and Microphone on the panel as icons", () => {
    show(state([{ type: "ui/open" }]));
    expect(drawn("Collapse")).toEqual([true, "", true]);
    expect(drawn("Microphone")).toEqual([true, "", true]);
    expect(button("Run").classList.contains("icon")).toBe(false);
  });

  it("draws Dismiss as an icon once the task is done", () => {
    show(state([...started, { type: "done", task: "t1", summary: "Saved", steps: 0 }]));
    expect(drawn("Dismiss")).toEqual([true, "", true]);
  });
});

describe("the model label", () => {
  const label = () => root.querySelector<HTMLElement>("[data-part=task-model]");

  it("names the Qwen brain in the panel while the task runs", () => {
    show(state([...started, { type: "task_model", task: "t1", model: "qwen3.8-omni-flash-realtime", brain: true }, { type: "ui/open" }]));
    expect(label()?.hidden).toBe(false);
    expect(label()?.textContent).toBe("Qwen Omni · realtime");
    expect(label()?.getAttribute("data-brain")).toBe("true");
    expect(label()?.title).toContain("qwen3.8-omni-flash-realtime");
  });

  it("names Streaming, and any other realtime model by its own name, never as Qwen Omni", () => {
    show(state([...started, { type: "task_model", task: "t1", model: "gemini-4-live", brain: true }, { type: "ui/open" }]));
    expect(label()?.textContent).toBe("Streaming · Gemini Live");
    expect(label()?.title).toContain("gemini-4-live");
    show(state([...started, { type: "task_model", task: "t1", model: "qwen4", brain: true }, { type: "ui/open" }]));
    expect(label()?.textContent).toBe("qwen4");
  });

  it("names the configured model by its own name, with provider and maker on hover", () => {
    show(state([...started, { type: "task_model", task: "t1", model: "openrouter/anthropic/claude-haiku-5.5", brain: false }, { type: "ui/open" }]));
    expect(label()?.textContent).toBe("claude-haiku-5.5");
    expect(label()?.title).toBe("openrouter/anthropic/claude-haiku-5.5");
    expect(label()?.getAttribute("data-brain")).toBe("false");
  });

  it("shows nothing until the bridge says", () => {
    show(state([...started, { type: "ui/open" }]));
    expect(label()?.hidden).toBe(true);
  });
});

describe("private mode", () => {
  const sharingMail: OverlayInput[] = [
    { type: "ui/setPreferences", chosen: { defaultView: "pill", sharing: { kind: "app", app: "Mail" } } },
    ...started,
  ];

  it("shows the shared app in the pill while the task runs", () => {
    show(state([...sharingMail, { type: "step", task: "t1", n: 1, title: "Reading the inbox", dry: false }]));
    expect(text("[data-part=pill] [data-part=tag]")).toBe("Sharing: Mail");
  });

  it("shows the shared app in the panel while the task runs", () => {
    show(state([...sharingMail, { type: "ui/open" }]));
    expect(text("[data-part=sharing]")).toBe("Sharing: Mail");
    expect(root.querySelector<HTMLElement>("[data-part=sharing]")?.hidden).toBe(false);
  });

  it("shows no sharing label when every app is shared", () => {
    show(state(started));
    expect(root.querySelector("[data-part=pill] [data-part=tag]")).toBeNull();
    show(state([...started, { type: "ui/open" }]));
    expect(root.querySelector<HTMLElement>("[data-part=sharing]")?.hidden).toBe(true);
  });
});

describe("when listening stops on its own", () => {
  const WHY = "Dictation is off on this Mac. Turn it on in System Settings → Keyboard → Dictation, then reopen Vayun.";
  const prompt = state([{ type: "ui/open" }]);
  const note = (): HTMLElement => root.querySelector<HTMLElement>("[data-part=voice-note]") as HTMLElement;

  it("greys out the mic and shows why under the input on the next draw", () => {
    const voice: { available: boolean; reason: string | null; stopped: string | null } = { available: true, reason: null, stopped: null };
    show = createView(root, () => {}, () => keyLabels(defaultBindings("mac"), "mac"), voice, noHistory);
    show(prompt);
    expect([button("Microphone").disabled, note().textContent]).toEqual([false, "Listening with dictation."]);
    expect(button("Microphone").querySelector("kbd")).not.toBeNull();
    Object.assign(voice, { available: false, reason: WHY, stopped: WHY });
    show(prompt);
    const mic = button("Microphone");
    expect([mic.disabled, mic.title, mic.getAttribute("aria-pressed"), mic.querySelector("kbd")]).toEqual([true, WHY, "false", null]);
    expect([note().hidden, note().textContent]).toEqual([false, WHY]);
    expect((root.querySelector("textarea") as HTMLTextAreaElement).placeholder).toBe("Type what to do (voice is not available here)");
  });

  it("after a passing stop keeps the mic usable and shows why under the input", () => {
    const why = "No microphone was found. Turn the mic off and on, or reopen the bar, to try again. You can type instead.";
    show = createView(root, () => {}, () => NO_KEY_LABELS, { available: true, reason: null, stopped: why }, noHistory);
    show(prompt);
    expect([button("Microphone").disabled, button("Microphone").getAttribute("title")]).toEqual([false, null]);
    expect([note().hidden, note().textContent]).toEqual([false, why]);
  });

  it("shows the note for a spoken task kept in the entry because it is short", () => {
    const held = "Heard \u201c英语\u201d. That is short for a task: press Run to run it, or say or type more.";
    show = createView(root, () => {}, () => NO_KEY_LABELS, { available: true, reason: null, stopped: null, held }, noHistory);
    show(prompt);
    expect([button("Microphone").disabled, note().hidden, note().textContent]).toEqual([false, false, held]);
  });

  it("shows no note when voice was never there", () => {
    show = createView(root, () => {}, () => NO_KEY_LABELS, false, noHistory);
    show(prompt);
    expect(note().hidden).toBe(true);
  });
});

describe("who is listening", () => {
  const mac = { available: true, name: "Mac dictation" };
  const done: OverlayInput[] = [...started, { type: "done", task: "t1", summary: "Saved", steps: 1 }];
  const note = (): HTMLElement => root.querySelector<HTMLElement>("[data-part=voice-note]") as HTMLElement;
  const input = (): HTMLTextAreaElement => root.querySelector("textarea") as HTMLTextAreaElement;
  const pressed = (): string | null => button("Microphone").getAttribute("aria-pressed");
  const inPanel = (inputs: OverlayInput[]): OverlayState => inputs.reduce(reduce, initialState({ defaultView: "panel", micOn: true }));

  beforeEach(() => {
    show = createView(root, (intent) => intents.push(intent), () => keyLabels(defaultBindings("mac"), "mac"), mac, noHistory);
  });

  it("names dictation while it listens for a task", () => {
    show(state([{ type: "ui/open" }]));
    expect([pressed(), note().hidden, note().textContent]).toEqual(["true", false, "Listening with Mac dictation."]);
  });

  it("asks for a spoken or typed follow-up under the answer", () => {
    show(state([...done, { type: "ui/open" }]));
    expect([pressed(), note().textContent]).toEqual(["true", "Listening for a follow-up with Mac dictation."]);
    expect(input().placeholder).toBe("Say or type a follow-up");
  });

  it("shows the mic off, and how to talk, in a panel nobody opened; its mic opens it", () => {
    show(inPanel(done));
    expect([pressed(), note().textContent]).toEqual(["false", "Not listening. Click the mic or press ⌥Space to talk."]);
    expect(input().placeholder).toBe("Follow up");
    button("Microphone").click();
    expect(intents).toEqual([{ type: "open" }]);
  });

  it("asks for a click when the panel was open before the task ended", () => {
    show(state([...started, { type: "ui/open" }, { type: "done", task: "t1", summary: "Saved", steps: 1 }]));
    expect([pressed(), note().textContent]).toEqual(["false", "Not listening. Click the mic or press ⌘D to talk."]);
    button("Microphone").click();
    expect(intents).toEqual([{ type: "open" }]);
  });

  it("tells of typed text, and says why it does not listen", () => {
    show(state([{ type: "ui/open" }]));
    for (const text of ["use the red one", ""]) {
      input().value = text;
      input().dispatchEvent(new Event("input", { bubbles: true }));
    }
    expect(intents).toEqual([{ type: "typed", text: "use the red one" }, { type: "typed", text: "" }]);
    show(state([{ type: "ui/open" }, { type: "ui/typed", text: "in colour" }]));
    expect([pressed(), note().textContent]).toEqual(["false", "Not listening while the box has text you typed."]);
  });

  it("shows the mic unlit after listening stopped on its own", () => {
    show = createView(root, () => {}, () => NO_KEY_LABELS, { available: true, stopped: "No microphone was found." }, noHistory);
    show(state([{ type: "ui/open" }]));
    expect([pressed(), input().placeholder]).toEqual(["false", "Type what to do"]);
  });

  it("says the mic is off, and turns it on with a click", () => {
    show(state([...done, { type: "ui/open" }, { type: "ui/toggleMic" }]));
    expect([pressed(), note().textContent]).toEqual(["false", "Not listening. The mic is off."]);
    button("Microphone").click();
    expect(intents).toEqual([{ type: "toggleMic" }]);
  });

  it("shows no live mic while a task runs", () => {
    show(state([...started, { type: "ui/open" }]));
    const mic = button("Microphone");
    expect([pressed(), mic.disabled, mic.title, note().hidden]).toEqual(["false", true, "Dictation waits until the task ends", false]);
    expect(note().textContent).toBe("Not listening while the task runs.");
  });

  it("says nothing of listening during a task when dictation could not have listened", () => {
    const running: OverlayInput[] = [...started, { type: "ui/open" }];
    show(state([{ type: "ui/toggleMic" }, ...running]));
    expect(note().hidden).toBe(true);
    const cloud = state(running);
    show({ ...cloud, liveVoice: { ...cloud.liveVoice, on: true } });
    expect(note().hidden).toBe(true);
    show = createView(root, () => {}, () => NO_KEY_LABELS, { available: false }, noHistory);
    show(state(running));
    expect(note().hidden).toBe(true);
  });

  it("says it does not listen while a task runs, whatever stopped it before", () => {
    show = createView(root, () => {}, () => NO_KEY_LABELS, { available: true, stopped: "No microphone was found." }, noHistory);
    show(state([...started, { type: "ui/open" }]));
    expect(note().textContent).toBe("Not listening while the task runs.");
  });

  it("says in the panel what voice lost, also after it withdrew the task it had begun", () => {
    const lost = "Didn't catch that request: say it again";
    const running = state(started);
    const listening = { ...running, liveVoice: { ...running.liveVoice, on: true, listening: true } };
    const after = [{ type: "stopped", task: "t1", withdrawn: true }, { type: "voice_alert", text: lost }] as OverlayInput[];
    const alerted = after.reduce(reduce, listening);
    show(alerted);
    const line = () => root.querySelector('[data-part="cloud-status"]')?.textContent ?? "";
    expect(line().startsWith(`${lost}. Cloud voice on:`)).toBe(true);
    show(reduce(alerted, { type: "ui/voiceAlertExpired", text: lost }));
    expect(line().startsWith("Cloud voice on:")).toBe(true);
    show(reduce(listening, { type: "voice_alert", text: "Not sent: “OPEN MY NOTES”" }));
    expect(root.querySelector("[data-part=pill] [data-part=title]")?.textContent).toBe("Not sent: “Open my notes”");
  });

  it("leaves the line to Cloud voice while that has the microphone", () => {
    const open = state([{ type: "ui/open" }]);
    show({ ...open, liveVoice: { ...open.liveVoice, on: true } });
    expect(note().hidden).toBe(true);
  });

  it("goes without the key when none is set", () => {
    show = createView(root, () => {}, () => NO_KEY_LABELS, { available: true }, noHistory);
    show(inPanel(done));
    expect(note().textContent).toBe("Not listening. Click the mic to talk.");
    show(state([{ type: "ui/open" }]));
    expect(note().textContent).toBe("Listening with dictation.");
  });
});

describe("without voice", () => {
  const NO_VOICE = "Type what to do (voice is not available here)";
  const prompt = state([{ type: "ui/open" }]);
  const micOff = state([{ type: "ui/open" }, { type: "ui/toggleMic" }]);
  const opened = (inputs: OverlayInput[]): OverlayState => state([...inputs, { type: "ui/open" }]);
  const placeholder = (): string => (root.querySelector("textarea") as HTMLTextAreaElement).placeholder;

  beforeEach(() => {
    show = createView(root, (intent) => intents.push(intent), () => NO_KEY_LABELS, false, noHistory);
  });

  it("asks for typing only, whether the mic is on or off", () => {
    show(prompt);
    expect(placeholder()).toBe(NO_VOICE);
    show(micOff);
    expect(placeholder()).toBe(NO_VOICE);
  });

  it("greys out the mic, says why, and never shows it pressed", () => {
    for (const shown of [prompt, micOff]) {
      show(shown);
      const mic = button("Microphone");
      expect([mic.disabled, mic.title, mic.getAttribute("aria-pressed")]).toEqual([
        true,
        "Voice is not available here",
        "false",
      ]);
    }
  });

  it("puts no key cap on the mic, though other buttons keep theirs", () => {
    show = createView(root, () => {}, () => keyLabels(defaultBindings("mac"), "mac"), false, noHistory);
    show(prompt);
    expect(button("Microphone").querySelector("kbd")).toBeNull();
    const act = [...root.querySelectorAll("button")].find((b) => b.firstChild?.textContent === "Act");
    expect(act?.querySelector("kbd")?.textContent).toBe("⌘1");
  });

  it("keeps the running and follow-up placeholders", () => {
    show(opened(started));
    expect(placeholder()).toBe("Change course: type and press Enter");
    show(opened([...started, { type: "done", task: "t1", summary: "Saved", steps: 1 }]));
    expect(placeholder()).toBe("Follow up");
  });
});

describe("a question's picture", () => {
  const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
  const MISSING = "No picture of the area could be shown, so this cannot be allowed.";
  const QUESTION = "Allow clicks in this area of Ledger, again and again until the time limit, as long as the cell is lit?";
  const working: OverlayInput[] = [...started, { type: "step", task: "t1", n: 1, title: "Watching the window", dry: false }];
  const ask = (preview?: unknown, extra: Record<string, unknown> = {}): OverlayInput =>
    ({ type: "confirm", task: "t1", id: "c1", question: QUESTION, allow: "Allow", preview, ...extra }) as OverlayInput;
  const images = (): HTMLImageElement[] => [...root.querySelectorAll("img")];
  /** The question's own buttons, in the panel or the pill. */
  const buttons = (): string[] =>
    [...root.querySelectorAll("[data-part=ask] .actions button, [data-part=pill] button")].map(
      (b) => b.textContent?.trim() || (b.getAttribute("aria-label") ?? ""),
    );
  const missing = (): HTMLElement | null => root.querySelector<HTMLElement>("[data-part=picture-missing]");

  /**
   * Where things are in the panel, as the test lays them out: every element has no height until placed, as in
   * jsdom. `later` waits for `look()`, as the page waits for its next frame.
   */
  const sight = (() => {
    let boxes = new Map<Element, { top: number; bottom: number }>();
    let queued: (() => void)[] = [];
    let hidden = false;
    let shown: (() => void)[] = [];
    let hiding: (() => void)[] = [];
    // A clock of its own: time passes only through `wait`, and runs the timers that fall due.
    let clock = 0;
    let timers: { at: number; run: () => void }[] = [];
    const seeing: Seeing = {
      edges: (node) => boxes.get(node) ?? { top: 0, bottom: 0 },
      later: (run) => void queued.push(run),
      hidden: () => hidden,
      onShown: (run) => void shown.push(run),
      onHidden: (run) => void hiding.push(run),
      now: () => clock,
      after: (ms, run) => void timers.push({ at: clock + ms, run }),
    };
    return {
      seeing,
      reset(): void {
        boxes = new Map();
        queued = [];
        hidden = false;
        shown = [];
        hiding = [];
        clock = 0;
        timers = [];
      },
      /** The page stops being visible (its window covered or minimised), or becomes visible again. */
      setHidden(now: boolean): void {
        hidden = now;
        if (now) hiding.forEach((run) => run());
        else shown.forEach((run) => run());
      },
      /** Lets `ms` pass, running each timer as it falls due. */
      wait(ms: number): void {
        const end = clock + ms;
        for (;;) {
          const next = timers.filter((t) => t.at <= end).sort((a, b) => a.at - b.at)[0];
          if (next === undefined) break;
          timers = timers.filter((t) => t !== next);
          clock = Math.max(clock, next.at);
          next.run();
        }
        clock = end;
      },
      /** Lets `ms` pass without running any timer, as a page whose timers run late (WebKit offscreen, a busy page). */
      late(ms: number): void {
        clock += ms;
      },
      /** Lets a part that is in view stay there long enough to count as seen. */
      dwell(): void {
        this.wait(SEEN_AFTER_MS);
      },
      /** Places each part, by selector, at [top, bottom]; the panel's scroll area is `body`, the question's pinned footer `actions`. */
      place(parts: Record<string, [number, number]>): void {
        const selectors: Record<string, string> = {
          body: "[data-part=panel-body]",
          actions: "[data-part=ask-foot]",
          question: "[data-part=question]",
          picture: "[data-part=ask] img",
          screenText: "[data-part=screen-text]",
        };
        for (const [name, [top, bottom]] of Object.entries(parts)) {
          const node = root.querySelector(selectors[name] ?? name);
          if (node === null) throw new Error(`nothing to place for ${name}`);
          boxes.set(node, { top, bottom });
        }
      },
      /** Runs what waited for the page to be laid out. */
      look(): void {
        const now = queued;
        queued = [];
        for (const run of now) run();
      },
      /** The person scrolls the panel's body. */
      scroll(): void {
        root.querySelector("[data-part=panel-body]")?.dispatchEvent(new Event("scroll"));
      },
    };
  })();

  /** Everything in plain view: a tall scroll area with the question, the picture and the text in it. */
  const allInView = (): void => {
    sight.place({ body: [0, 1000], actions: [960, 1000], question: [10, 100], picture: [110, 400] });
    if (root.querySelector("[data-part=screen-text]:not([hidden])") !== null) sight.place({ screenText: [410, 500] });
    sight.look();
    sight.dwell();
  };

  /** The view and the reducer together, as the controller joins them: the view's reports reach the state. */
  function live(inputs: OverlayInput[]): { current: () => OverlayState; handle: (input: OverlayInput) => void } {
    sight.reset();
    let current = state(inputs);
    const handle = (input: OverlayInput): void => {
      current = reduce(current, input);
      draw(current);
    };
    const draw = createView(
      root,
      (intent) => {
        intents.push(intent);
        if (intent.type === "picture") handle({ type: intent.shown ? "ui/pictureShown" : "ui/pictureFailed", id: intent.id });
        if (intent.type === "seen") handle({ type: "ui/partSeen", id: intent.id, part: intent.part });
        if (intent.type === "close" || intent.type === "open") handle({ type: `ui/${intent.type}` });
      },
      () => NO_KEY_LABELS,
      true,
      noHistory,
      sight.seeing,
    );
    root.replaceChildren();
    draw(current);
    return { current: () => current, handle };
  }

  const load = (image: HTMLImageElement | undefined, width: number, height: number): void => {
    Object.defineProperty(image, "naturalWidth", { value: width, configurable: true });
    Object.defineProperty(image, "naturalHeight", { value: height, configurable: true });
    image?.dispatchEvent(new Event("load"));
  };

  it.each(["native-visual-read", "native-private-read", "native-recap-model"])("opens %s without a picture and waits for its last line before Allow", (id) => {
    const question = "Share the foreground window?\n" + "Window details ".repeat(20) + "\nLocal model only.";
    const view = live([...working, { type: "ui/close" }, ask(undefined, { id, question })]);
    expect(view.current().view).toBe("panel");
    expect(text("[data-part=question]")).toBe(question);
    expect(images()).toEqual([]);
    sight.place({ body: [0, 300], actions: [260, 300], question: [10, 400] });
    sight.look();
    sight.dwell();
    expect(buttons()).toEqual(["Skip"]);
    expect(button("Show the rest")).toBeDefined();
    expect(routeShortcut("allow", view.current())).toBeNull();
    view.handle({ type: "ui/answer", allow: true });
    expect(view.current().phase).toBe("confirm");
    sight.place({ question: [-150, 240] });
    sight.scroll();
    sight.dwell();
    expect(buttons()).toEqual(["Allow", "Skip"]);
    expect(routeShortcut("allow", view.current())).toEqual({ type: "answer", allow: true });
    view.handle({ type: "ui/answer", allow: true });
    expect(view.current().view).toBe("pill");
  });

  it("requires a fresh panel review after collapsing a local visual question and never waives a missing picture", () => {
    const view = live([...working, ask(undefined, { id: "native-visual-act" })]);
    sight.place({ body: [0, 300], actions: [260, 300], question: [10, 120] });
    sight.look();
    sight.dwell();
    expect(buttons()).toContain("Allow");
    button("Collapse").click();
    expect(buttons()).toEqual(["Expand", "Skip"]);
    expect(routeShortcut("allow", view.current())).toBeNull();
    button("Expand").click();
    expect(buttons()).toEqual(["Skip"]);
    view.handle(ask("", { id: "native-visual-new" }));
    sight.look();
    sight.dwell();
    expect(missing()?.hidden).toBe(false);
    expect(buttons()).toEqual(["Skip"]);
    expect(routeShortcut("allow", view.current())).toBeNull();
  });

  it("opens the panel, with the whole question, the picture and the buttons, and offers Allow only once it is shown", () => {
    const view = live([...working, ask(PNG)]);
    expect(root.querySelector("[data-part=panel]")).not.toBeNull();
    expect(text("[data-part=question]")).toBe(QUESTION);
    const [image] = images();
    expect(image?.getAttribute("src")).toBe(PNG);
    expect(image?.getAttribute("alt")).toBe("The area the clicks are limited to");
    // Before the picture is drawn there is nothing to allow.
    expect(buttons()).toContain("Skip");
    expect(buttons()).not.toContain("Allow");
    expect(routeShortcut("allow", view.current())).toBeNull();
    load(image, 480, 300);
    expect(view.current().confirm?.picture).toBe("shown");
    // Drawn, but not yet looked at in the panel.
    expect(buttons()).not.toContain("Allow");
    allInView();
    expect(view.current().confirm?.seen).toEqual(["picture", "question"]);
    expect(routeShortcut("allow", view.current())).toEqual({ type: "answer", allow: true });
    expect(() => button("Allow")).not.toThrow();
    expect(missing()?.hidden).toBe(true);
    const question = root.querySelector("[data-part=question]") as Node;
    expect(question.compareDocumentPosition(image as Node)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect((image as Node).compareDocumentPosition(button("Allow"))).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    button("Allow").click();
    expect(intents.at(-1)).toEqual({ type: "answer", allow: true });
  });

  it.each([
    ["a wrong prefix", "data:image/gif;base64,R0lGODlhAQABAAAAACw="],
    ["a javascript: URL", "javascript:alert(1)"],
    ["a remote URL", "https://example.com/a.png"],
    ["an SVG", "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="],
    ["characters that are not base64", 'data:image/png;base64,x" onerror="alert(1)'],
    ["one over the length limit", `data:image/png;base64,${"A".repeat(98_304)}`],
    ["a number", 7],
    ["the parser's mark for one that may not be shown", ""],
  ])("for %s, says no picture could be shown and offers no Allow", (_name, preview) => {
    const view = live([...working, ask(preview)]);
    expect(routeShortcut("allow", view.current())).toBeNull();
    expect(images()).toEqual([]);
    expect(text("[data-part=question]")).toBe(QUESTION);
    expect(missing()?.hidden).toBe(false);
    expect(missing()?.textContent).toBe(MISSING);
    expect(buttons()).toEqual(["Skip"]);
  });

  it.each<[string, (image: HTMLImageElement | undefined) => void]>([
    ["fails to load", (image) => image?.dispatchEvent(new Event("error"))],
    ["is wider than 1024 px", (image) => load(image, 1025, 300)],
    ["is taller than 1024 px", (image) => load(image, 300, 1025)],
    ["decodes to nothing", (image) => load(image, 0, 0)],
  ])("when the picture %s, says no picture could be shown and offers no Allow", (_name, happen) => {
    const view = live([...working, ask(PNG)]);
    happen(images()[0]);
    expect(view.current().confirm?.picture).toBe("missing");
    expect(routeShortcut("allow", view.current())).toBeNull();
    expect(routeShortcut("skip", view.current())).toEqual({ type: "answer", allow: false });
    expect(images()).toEqual([]);
    expect(missing()?.hidden).toBe(false);
    expect(missing()?.textContent).toBe(MISSING);
    expect(buttons()).toEqual(["Skip"]);
  });

  describe("below the fold", () => {
    const SCREEN = ["Invoices", "Row 3 · Paid"];
    /** A scroll area 300 px tall whose bottom 40 px the question's buttons cover; `by` is how far it is scrolled. */
    const layout = (by: number): void => {
      sight.place({
        body: [0, 300],
        actions: [260, 300],
        question: [10 - by, 120 - by],
        picture: [130 - by, 430 - by],
        screenText: [440 - by, 500 - by],
      });
    };

    it("offers Allow only once the picture, the question and the window's text have each been in view", () => {
      const view = live([...working, ask(PNG, { screen_text: SCREEN })]);
      load(images()[0], 480, 600);
      layout(0);
      sight.look();
      sight.dwell();
      // The question is in view, the top of the picture too, but not its bottom, nor the window's text.
      expect(view.current().confirm?.seen).toEqual(["question"]);
      expect(buttons()).toEqual(["Skip"]);
      expect(routeKey("Cmd+Enter", defaultBindings("mac"), view.current())).toBeNull();
      // Scrolled so the window's text sits under the buttons: the picture's bottom is now in view, the text is not.
      layout(205);
      sight.scroll();
      sight.dwell();
      expect(view.current().confirm?.seen).toEqual(["question", "picture"]);
      expect(buttons()).toEqual(["Skip"]);
      // Scrolled further: the text is above the buttons.
      layout(250);
      sight.scroll();
      sight.dwell();
      expect(view.current().confirm?.seen).toEqual(["question", "picture", "screenText"]);
      expect(buttons()).toEqual(["Allow", "Skip"]);
      expect(routeKey("Cmd+Enter", defaultBindings("mac"), view.current())).toEqual({ type: "answer", allow: true });
    });

    it("never offers Allow while nothing has any height, as when the panel is not laid out", () => {
      const view = live([...working, ask(PNG, { screen_text: SCREEN })]);
      load(images()[0], 480, 300);
      sight.look();
      sight.scroll();
      expect(view.current().confirm?.seen).toEqual([]);
      expect(buttons()).toEqual(["Skip"]);
    });

    it("counts nothing seen before the picture is drawn", () => {
      const view = live([...working, ask(PNG)]);
      layout(0);
      sight.look();
      sight.scroll();
      expect(view.current().confirm?.seen).toEqual([]);
    });
  });

  it("counts nothing seen while the page is hidden, and looks again once it can be seen", () => {
    const view = live([...working, ask(PNG)]);
    load(images()[0], 480, 300);
    sight.setHidden(true);
    allInView();
    sight.scroll();
    expect(view.current().confirm?.seen).toEqual([]);
    expect(buttons()).toEqual(["Skip"]);
    sight.setHidden(false);
    sight.dwell();
    expect(view.current().confirm?.seen).toEqual(["picture", "question"]);
    expect(buttons()).toEqual(["Allow", "Skip"]);
  });

  it("must be drawn and seen again after the panel is collapsed and opened, and Cmd+Enter does nothing meanwhile", () => {
    const view = live([...working, ask(PNG)]);
    load(images()[0], 480, 300);
    allInView();
    expect(buttons()).toContain("Allow");
    const first = images()[0];
    button("Collapse").click();
    expect(view.current().view).toBe("pill");
    expect(view.current().confirm).toMatchObject({ picture: "pending", seen: [] });
    expect(routeKey("Cmd+Enter", defaultBindings("mac"), view.current())).toBeNull();
    expect(routeShortcut("allow", view.current())).toBeNull();
    // A late load of the picture let go of says nothing.
    load(first, 480, 300);
    expect(view.current().confirm?.picture).toBe("pending");
    button("Expand").click();
    const second = images()[0];
    expect(second).not.toBe(first);
    expect(buttons()).toEqual(["Skip"]);
    load(second, 480, 300);
    expect(buttons()).toEqual(["Skip"]);
    allInView();
    expect(buttons()).toEqual(["Allow", "Skip"]);
  });

  it("is drawn at a picture of exactly 1024 px each way", () => {
    const view = live([...working, ask(PNG)]);
    load(images()[0], 1024, 1024);
    expect(view.current().confirm?.picture).toBe("shown");
  });

  it("is never drawn from a state that holds a bad one", () => {
    const asked = { ...state([...working, ask(PNG)]) };
    show({ ...asked, confirm: { ...(asked.confirm as NonNullable<OverlayState["confirm"]>), preview: "javascript:alert(1)" } });
    expect(images()).toEqual([]);
  });

  it.each<[string, unknown]>([
    ["a valid one", PNG],
    ["an invalid one", "javascript:alert(1)"],
  ])("with %s, is never in the pill, which shows neither it nor Allow", (_name, preview) => {
    show(state([...working, ask(preview), { type: "ui/close" }]));
    expect(root.querySelector("[data-part=pill]")).not.toBeNull();
    expect(root.querySelector("[data-part=pill] img")).toBeNull();
    expect(text("[data-part=title]")).toBe("Open the panel to review");
    expect(buttons()).not.toContain("Allow");
    expect(root.innerHTML).not.toContain("base64");
    button("Expand").click();
    expect(intents.at(-1)).toEqual({ type: "open" });
  });

  it("leaves a question without a picture as it was, in the pill, with Allow", () => {
    show(state([...working, ask()]));
    expect(root.querySelector("[data-part=pill]")).not.toBeNull();
    expect(text("[data-part=title]")).toBe(QUESTION);
    expect(() => button("Allow")).not.toThrow();
    show(state([...working, ask(), { type: "ui/open" }]));
    expect(missing()?.hidden).toBe(true);
    expect(() => button("Allow")).not.toThrow();
  });

  it("shows the bridge's question, the text in the area and the assistant's words in their own labelled blocks, as text", () => {
    const screen_text = ["<b>Row 3</b>", '<img src=x onerror="alert(1)">'];
    const target = "the <script>alert(1)</script> cell";
    live([...working, ask(PNG, { screen_text, target })]);
    const block = (part: string): HTMLElement => root.querySelector(`[data-part=${part}]`) as HTMLElement;
    expect(block("question-block").querySelector(".ask-label")?.textContent).toBe("Vayun");
    expect(block("screen-text").querySelector(".ask-label")?.textContent).toBe("Text in the area, as read from your window");
    expect(block("target").querySelector(".ask-label")?.textContent).toBe("The assistant describes it as");
    expect([...block("screen-text").querySelectorAll("li")].map((li) => li.textContent)).toEqual(screen_text);
    expect(block("target").querySelector(".target-text")?.textContent).toBe(`“${target}”`);
    // Rendered literally: no element came from the text.
    expect(root.querySelector("[data-part=ask] b, [data-part=ask] script")).toBeNull();
    expect(root.querySelectorAll("img")).toHaveLength(1);
    // Three separate blocks, not one inside another.
    for (const [a, b] of [["question-block", "screen-text"], ["screen-text", "target"], ["question-block", "target"]] as const) {
      expect(block(a).contains(block(b))).toBe(false);
      expect(block(b).contains(block(a))).toBe(false);
    }
  });

  it("shows neither block when the screen text or the target broke their limits, and cannot be allowed", () => {
    const view = live([...working, ask(PNG, { screen_text: ["x".repeat(81)], target: "y".repeat(201) })]);
    expect(missing()?.hidden).toBe(false);
    expect(images()).toEqual([]);
    expect(buttons()).toEqual(["Skip"]);
    expect(routeShortcut("allow", view.current())).toBeNull();
    expect(root.querySelector<HTMLElement>("[data-part=screen-text]")?.hidden).toBe(true);
    expect(root.querySelector<HTMLElement>("[data-part=target]")?.hidden).toBe(true);
    expect(root.textContent).not.toContain("x".repeat(81));
  });

  it.each<[string, OverlayInput]>([
    ["the question is answered", { type: "ui/answer", allow: false }],
    ["the task is stopped", { type: "stopped", task: "t1" }],
    ["the task is done", { type: "done", task: "t1", summary: "Clicked it", steps: 2 }],
  ])("goes when %s", (_name, input) => {
    show(state([...working, ask(PNG)]));
    expect(images()).toHaveLength(1);
    show(state([...working, ask(PNG), input]));
    expect(root.querySelector("img")).toBeNull();
    expect(root.innerHTML).not.toContain("base64");
  });

  it("is let go when the panel gives way to the pill", () => {
    show(state([...working, ask(PNG)]));
    const inPanel = images()[0];
    show(state([...working, ask(PNG), { type: "ui/close" }]));
    expect(inPanel?.isConnected).toBe(false);
    expect(inPanel?.hasAttribute("src")).toBe(false);
  });

  describe("taller than the panel: the scroll hint and Show the rest", () => {
    const SCREEN = ["Invoices", "Row 3 · Paid"];
    const HINT = "Scroll down to see the whole question; Take over appears once you have.";
    const takeOver = (extra: Record<string, unknown> = {}): OverlayInput =>
      ask(PNG, { allow: "Take over", screen_text: SCREEN, ...extra });
    const hint = (): HTMLElement | null => root.querySelector<HTMLElement>("[data-part=scroll-hint]");
    const showRest = (): HTMLButtonElement | null => root.querySelector<HTMLButtonElement>("[data-part=show-rest]");
    const seenIntents = (): Intent[] => intents.filter((intent) => intent.type === "seen");

    /**
     * The panel body as a scroll area 300 px tall over `height` px of content, its footer (hint and buttons) pinned
     * over its bottom 60 px. Setting `scrollTop` clamps as a browser does, and moves nothing until `follow()`.
     */
    function scrollArea(height: number): { body: HTMLElement; follow: (parts: Record<string, [number, number]>) => void } {
      const body = root.querySelector("[data-part=panel-body]") as HTMLElement;
      let top = 0;
      Object.defineProperty(body, "clientHeight", { value: 300, configurable: true });
      Object.defineProperty(body, "scrollHeight", { value: height, configurable: true });
      Object.defineProperty(body, "scrollTop", {
        configurable: true,
        get: () => top,
        set: (to: number) => void (top = Math.max(0, Math.min(height - 300, to))),
      });
      Object.defineProperty(root.querySelector("[data-part=ask-foot]"), "offsetHeight", { value: 60, configurable: true });
      return {
        body,
        /**
         * Lays the parts out at the current scroll position, then the browser's scroll event comes, and the person
         * stays there for SEEN_AFTER_MS.
         */
        follow(parts) {
          const moved = Object.fromEntries(Object.entries(parts).map(([name, [a, b]]) => [name, [a - top, b - top]]));
          sight.place({ body: [0, 300], actions: [240, 300], ...moved } as Record<string, [number, number]>);
          sight.scroll();
          sight.dwell();
        },
      };
    }
    const PARTS: Record<string, [number, number]> = { question: [10, 120], picture: [130, 430], screenText: [440, 500] };

    /** A question whose picture is drawn and looked at once, at the top: only the question is seen. */
    function tall(height = 560, extra: Record<string, unknown> = {}): ReturnType<typeof live> & ReturnType<typeof scrollArea> {
      const view = live([...working, takeOver(extra)]);
      load(images()[0], 480, 600);
      const area = scrollArea(height);
      sight.place({ body: [0, 300], actions: [240, 300], ...PARTS });
      sight.look();
      sight.dwell();
      return { ...view, ...area };
    }

    it("says to scroll while Allow is withheld for parts not yet in view, and offers Show the rest", () => {
      const view = tall();
      expect(view.current().confirm?.seen).toEqual(["question"]);
      expect(buttons()).toEqual(["Skip"]);
      expect(hint()?.textContent).toContain(HINT);
      expect(showRest()?.textContent).toBe("Show the rest");
      expect(showRest()?.disabled).toBe(false);
      // Near the question's buttons: in the same pinned footer, above them.
      const foot = root.querySelector("[data-part=ask-foot]") as HTMLElement;
      expect(foot.contains(hint())).toBe(true);
      expect(foot.firstElementChild).toBe(hint());
    });

    it("names the question's own allow button, not Take over", () => {
      tall(560, { allow: "Start clicking" });
      expect(buttons()).toEqual(["Skip"]);
      expect(hint()?.textContent).toContain("Scroll down to see the whole question; Start clicking appears once you have.");
      expect(hint()?.textContent).not.toContain("Take over");
    });

    it("says nothing before the parts were first looked for, as right after the picture is drawn", () => {
      live([...working, takeOver()]);
      load(images()[0], 480, 600);
      expect(buttons()).toEqual(["Skip"]);
      expect(hint()).toBeNull();
    });

    it("scrolls towards what is not seen, a page at most, reports nothing seen by itself, and goes once Allow is offered", () => {
      const view = tall();
      const before = seenIntents().length;
      showRest()?.click();
      // Scrolled down until the picture's bottom is 8 px inside the visible band (430 - 240 + 8), within one page
      // (300 - 60 covered - 24 kept); but nothing moved into view yet as far as the view knows: only the visibility
      // check, on the scroll event, decides what was seen.
      expect(view.body.scrollTop).toBe(198);
      expect(seenIntents()).toHaveLength(before);
      expect(view.current().confirm?.seen).toEqual(["question"]);
      expect(buttons()).toEqual(["Skip"]);
      view.follow(PARTS);
      expect(view.current().confirm?.seen).toEqual(["question", "picture"]);
      expect(hint()).not.toBeNull();
      showRest()?.click();
      expect(view.body.scrollTop).toBe(260);
      expect(view.current().confirm?.seen).toEqual(["question", "picture"]);
      view.follow(PARTS);
      expect(view.current().confirm?.seen).toEqual(["question", "picture", "screenText"]);
      expect(buttons()).toEqual(["Take over", "Skip"]);
      expect(hint()).toBeNull();
      expect(showRest()).toBeNull();
    });

    it("never puts Show the rest where Take over appears, however often it is pressed", () => {
      const view = tall();
      const pressed: HTMLButtonElement[] = [];
      for (let i = 0; i < 10 && showRest() !== null; i += 1) {
        const rest = showRest() as HTMLButtonElement;
        // Its own line, above the answer buttons, at the far end from the first answer button; never in their row.
        expect(rest.parentElement).toBe(hint());
        expect(hint()?.lastElementChild).toBe(rest);
        expect(rest.closest(".actions")).toBeNull();
        expect(hint()?.nextElementSibling).toBe(root.querySelector("[data-part=ask-foot] > .actions"));
        pressed.push(rest);
        rest.click();
        view.follow(PARTS);
      }
      const allow = button("Take over");
      expect(pressed.length).toBeGreaterThan(0);
      for (const rest of pressed) {
        expect(rest).not.toBe(allow);
        expect(rest.isConnected).toBe(false);
      }
      // Take over takes the first slot of the buttons row, which Show the rest never had: the line Show the rest was in
      // is gone, so what is now where it was is not Take over.
      expect(allow.parentElement?.firstElementChild).toBe(allow);
      expect(root.querySelector("[data-part=ask-foot]")?.firstElementChild).toBe(allow.parentElement);
    });

    it("after a jump to the bottom past parts not seen, says to scroll up and scrolls up to them", () => {
      // A question longer than the area, then a jump straight to the bottom: the question's end and the picture's top
      // were never in view, so Allow stays away; they are above, so the hint and the button go up.
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      const area = scrollArea(1120);
      const parts: Record<string, [number, number]> = { question: [10, 280], picture: [290, 990], screenText: [1000, 1060] };
      area.follow(parts);
      sight.look();
      expect(hint()?.textContent).toContain("Scroll down to see the whole question;");
      area.body.scrollTop = 10_000;
      area.follow(parts);
      expect(area.body.scrollTop).toBe(820);
      expect(view.current().confirm?.seen).toEqual(["screenText"]);
      expect(buttons()).toEqual(["Skip"]);
      expect(hint()?.textContent).toContain("Scroll up to see the whole question; Take over appears once you have.");
      expect(showRest()?.disabled).toBe(false);
      const tops: number[] = [];
      for (let i = 0; i < 10 && showRest() !== null; i += 1) {
        const before = seenIntents().length;
        const rest = showRest() as HTMLButtonElement;
        expect(rest.parentElement).toBe(hint());
        rest.click();
        // Up by one page at most (240 visible - 24 kept), and nothing reported seen by the press itself.
        expect(seenIntents()).toHaveLength(before);
        tops.push(area.body.scrollTop);
        area.follow(parts);
      }
      expect(tops).toEqual([604, 388, 172]);
      expect(view.current().confirm?.seen).toEqual(["screenText", "picture", "question"]);
      expect(buttons()).toEqual(["Take over", "Skip"]);
      expect(showRest()).toBeNull();
    });

    it("cannot be pressed when nothing can scroll towards a part not seen", () => {
      // The text is under the footer and the area cannot scroll: the button can bring nothing into view.
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      scrollArea(300);
      sight.place({ body: [0, 300], actions: [240, 300], question: [10, 100], picture: [110, 230], screenText: [235, 290] });
      sight.look();
      sight.dwell();
      expect(view.current().confirm?.seen).toEqual(["picture", "question"]);
      expect(hint()).not.toBeNull();
      expect(showRest()?.disabled).toBe(true);
      expect(hint()?.textContent).toContain("Scroll to see the whole question;");
    });

    it("counts nothing seen while the footer covers the whole visible area", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      sight.place({ body: [0, 300], actions: [0, 300], ...PARTS });
      sight.look();
      sight.scroll();
      expect(view.current().confirm?.seen).toEqual([]);
      // A footer taller than the area, starting above it, covers it all too.
      sight.place({ actions: [-40, 300] });
      sight.scroll();
      expect(view.current().confirm?.seen).toEqual([]);
      expect(buttons()).toEqual(["Skip"]);
    });

    it("says nothing when the whole question fits and Take over is offered at once", () => {
      live([...working, takeOver()]);
      load(images()[0], 480, 300);
      allInView();
      sight.place({ screenText: [410, 500] });
      sight.scroll();
      expect(buttons()).toEqual(["Take over", "Skip"]);
      expect(hint()).toBeNull();
    });

    it("says nothing for a question without a picture, or one whose picture could not be shown", () => {
      show(state([...working, ask(), { type: "ui/open" }]));
      expect(button("Allow")).toBeDefined();
      expect(hint()).toBeNull();
      live([...working, takeOver()]);
      images()[0]?.dispatchEvent(new Event("error"));
      sight.place({ body: [0, 300], actions: [240, 300] });
      sight.look();
      sight.scroll();
      expect(buttons()).toEqual(["Skip"]);
      expect(hint()).toBeNull();
    });

    it("says nothing while the page cannot be seen, and says it again once it can", () => {
      const view = tall();
      expect(hint()).not.toBeNull();
      sight.setHidden(true);
      view.handle({ type: "ui/tick", at: 5_000 });
      expect(hint()).toBeNull();
      sight.setHidden(false);
      expect(view.current().confirm?.seen).toEqual(["question"]);
      expect(hint()).not.toBeNull();
    });

    it("says nothing on a hidden page even after a look, since Allow is withheld only for being hidden", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      sight.setHidden(true);
      sight.place({ body: [0, 300], actions: [240, 300], ...PARTS });
      sight.look();
      sight.scroll();
      expect(view.current().confirm?.seen).toEqual([]);
      expect(hint()).toBeNull();
    });

    it("keeps keyboard focus on Show the rest while it comes and goes, then in the question, never on Take over", () => {
      const view = tall();
      showRest()?.focus();
      // The rest comes into view and waits there, so the hint goes; it leaves before its time, so the hint is back.
      view.body.scrollTop = 260;
      sight.place({ body: [0, 300], actions: [240, 300], question: [-250, -140], picture: [-130, 170], screenText: [180, 240] });
      sight.scroll();
      expect(hint()).toBeNull();
      expect(document.activeElement).toBe(root.querySelector("[data-part=question]"));
      view.body.scrollTop = 0;
      sight.place({ body: [0, 300], actions: [240, 300], ...PARTS });
      sight.scroll();
      expect(document.activeElement).toBe(showRest());
      for (let i = 0; i < 10 && showRest() !== null; i += 1) {
        const rest = showRest() as HTMLButtonElement;
        // Pressing it again with the keyboard still works: focus did not fall back to the page in between.
        expect(document.activeElement).toBe(rest);
        rest.click();
        view.follow(PARTS);
      }
      expect(buttons()).toEqual(["Take over", "Skip"]);
      expect(document.activeElement).toBe(root.querySelector("[data-part=question]"));
      expect(document.activeElement).not.toBe(button("Take over"));
    });

    it("does not give a new question's Show the rest the focus the last question's had", () => {
      const view = tall();
      showRest()?.focus();
      // A new question comes while the hint has the focus; once its picture is drawn and its parts are looked for, its
      // own hint comes, which must not take the focus the last question's Show the rest had.
      view.handle(takeOver({ id: "c2" }));
      load(images()[0], 480, 600);
      expect(view.current().confirm?.id).toBe("c2");
      expect(hint()).toBeNull();
      const moved = document.activeElement;
      sight.place({ body: [0, 300], actions: [240, 300], ...PARTS });
      sight.look();
      sight.dwell();
      expect(hint()).not.toBeNull();
      expect(document.activeElement).toBe(moved);
      expect(document.activeElement).not.toBe(showRest());
    });

    it("does not take focus that is elsewhere when the hint goes", () => {
      const view = tall();
      view.body.tabIndex = -1;
      view.body.focus();
      showRest()?.click();
      view.follow(PARTS);
      showRest()?.click();
      view.follow(PARTS);
      expect(buttons()).toEqual(["Take over", "Skip"]);
      expect(document.activeElement).toBe(view.body);
    });

    /** Live regions whose words changed since the last call, by their words: what a screen reader would say. */
    function listen(): () => string[] {
      const watch = new MutationObserver(() => undefined);
      watch.observe(root, { childList: true, subtree: true, characterData: true });
      return () => {
        const regions = new Set<Element>();
        for (const record of watch.takeRecords()) {
          const inside = (record.target instanceof Element ? record.target : record.target.parentElement)?.closest("[role=status]");
          if (inside) regions.add(inside);
          for (const node of record.addedNodes) {
            if (!(node instanceof Element)) continue;
            for (const region of [node, ...node.querySelectorAll("[role=status]")]) {
              if (region.matches("[role=status]")) regions.add(region);
            }
          }
        }
        return [...regions]
          .filter((region) => region.isConnected)
          .map((region) => region.textContent ?? "")
          .filter((words) => words.includes("see the whole question"));
      };
    }

    it("tells a screen reader the hint once, not again each time it comes back with the same words", () => {
      const said = listen();
      const view = tall();
      expect(said()).toEqual([expect.stringContaining(HINT)]);
      // The rest comes into view and waits there, so the hint goes; it leaves before its time, so the hint is back.
      view.body.scrollTop = 260;
      sight.place({ body: [0, 300], actions: [240, 300], question: [-250, -140], picture: [-130, 170], screenText: [180, 240] });
      sight.scroll();
      expect(hint()).toBeNull();
      view.body.scrollTop = 0;
      sight.place({ body: [0, 300], actions: [240, 300], ...PARTS });
      sight.scroll();
      expect(hint()?.textContent).toContain(HINT);
      expect(said()).toEqual([]);
      // Once Take over is offered, nothing about scrolling is left for a screen reader to read, and nothing is said.
      showRest()?.click();
      view.follow(PARTS);
      showRest()?.click();
      view.follow(PARTS);
      expect(buttons()).toEqual(["Take over", "Skip"]);
      expect(said()).toEqual([]);
      expect(root.textContent).not.toContain("see the whole question");
    });

    it("tells a screen reader the hint again when its words change", () => {
      live([...working, takeOver()]);
      load(images()[0], 480, 600);
      const area = scrollArea(1120);
      const parts: Record<string, [number, number]> = { question: [10, 280], picture: [290, 990], screenText: [1000, 1060] };
      area.follow(parts);
      sight.look();
      const said = listen();
      area.body.scrollTop = 10_000;
      area.follow(parts);
      expect(said()).toEqual([expect.stringContaining("Scroll up to see the whole question")]);
    });
  });

  describe("a part counts as seen only once it has stayed in view", () => {
    const SCREEN = ["Invoices", "Row 3 · Paid"];
    const takeOver = (extra: Record<string, unknown> = {}): OverlayInput => ask(PNG, { allow: "Take over", screen_text: SCREEN, ...extra });
    const hint = (): HTMLElement | null => root.querySelector<HTMLElement>("[data-part=scroll-hint]");
    const body = (): HTMLElement => root.querySelector("[data-part=panel-body]") as HTMLElement;
    /** A 300 px scroll area over `height` px, its footer pinned over the bottom 60 px; parts laid out at the scroll. */
    function area(height: number): (parts: Record<string, [number, number]>) => void {
      let top = 0;
      Object.defineProperty(body(), "clientHeight", { value: 300, configurable: true });
      Object.defineProperty(body(), "scrollHeight", { value: height, configurable: true });
      Object.defineProperty(body(), "scrollTop", {
        configurable: true,
        get: () => top,
        set: (to: number) => void (top = Math.max(0, Math.min(height - 300, to))),
      });
      return (parts) => {
        const moved = Object.fromEntries(Object.entries(parts).map(([name, [a, b]]) => [name, [a - top, b - top]]));
        sight.place({ body: [0, 300], actions: [240, 300], ...moved } as Record<string, [number, number]>);
        sight.scroll();
      };
    }
    const PARTS: Record<string, [number, number]> = { question: [10, 120], picture: [130, 430], screenText: [440, 500] };
    const seen = (view: { current: () => OverlayState }): string[] => [...(view.current().confirm?.seen ?? [])].sort();

    it("is not seen when it was in view for less than SEEN_AFTER_MS, then scrolled away", () => {
      // On a Mac (12-18) a question in view for a frame or two, then scrolled out, counted as seen, and Take over came
      // with the question out of view.
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      const lay = area(560);
      lay(PARTS);
      sight.look();
      sight.wait(100);
      body().scrollTop = 200;
      lay(PARTS);
      sight.wait(2000);
      expect(seen(view)).not.toContain("question");
    });

    it("is seen once it has stayed in view for SEEN_AFTER_MS, with no scroll in between", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      area(560)(PARTS);
      sight.look();
      sight.wait(SEEN_AFTER_MS - 1);
      expect(seen(view)).toEqual([]);
      sight.wait(1);
      expect(seen(view)).toEqual(["question"]);
    });

    it("keeps counting while the panel scrolls, as long as the part stays in view", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      const lay = area(560);
      lay(PARTS);
      sight.look();
      sight.wait(300);
      body().scrollTop = 5;
      lay(PARTS);
      sight.wait(200);
      expect(seen(view)).toEqual(["question"]);
    });

    it("starts again when the part leaves the area and comes back", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      const lay = area(560);
      lay(PARTS);
      sight.look();
      sight.wait(300);
      body().scrollTop = 200;
      lay(PARTS);
      sight.wait(50);
      body().scrollTop = 0;
      lay(PARTS);
      sight.wait(400);
      expect(seen(view)).toEqual([]);
      sight.wait(100);
      expect(seen(view)).toEqual(["question"]);
    });

    it("does not count a part a late look finds gone, however long ago its wait began", () => {
      // From a review (headless Chrome, real timers and scroll events): in view from 0 ms, out of view at 495.9 ms, the
      // scroll event handled at 507.5 ms. When it left is not known, so its wait is thrown away.
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      const lay = area(560);
      lay(PARTS);
      sight.look();
      sight.late(495);
      body().scrollTop = 200;
      sight.late(12);
      lay(PARTS);
      expect(seen(view)).toEqual([]);
      sight.wait(2000);
      expect(seen(view)).not.toContain("question");
    });

    it("does not count a part that leaves before its time, when no timer ran meanwhile", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      const lay = area(560);
      lay(PARTS);
      sight.look();
      sight.late(300);
      body().scrollTop = 200;
      lay(PARTS);
      expect(seen(view)).toEqual([]);
      sight.wait(2000);
      expect(seen(view)).not.toContain("question");
    });

    it("does not count time the page was hidden, when it leaves after the page is shown again", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      const lay = area(560);
      lay(PARTS);
      sight.look();
      sight.late(300);
      sight.setHidden(true);
      sight.late(1000);
      sight.setHidden(false);
      sight.late(100);
      body().scrollTop = 200;
      lay(PARTS);
      expect(seen(view)).toEqual([]);
      sight.wait(2000);
      expect(seen(view)).not.toContain("question");
    });

    it("starts again when Show all steps pushes a part out, with no scroll or resize of the area", () => {
      // From a review: the steps unfolded above the question moved it out of view, nothing looked, and the look due
      // at the end of its wait found it gone and counted it, the wait never broken.
      const steps = [2, 3, 4].map((n): OverlayInput => ({ type: "step", task: "t1", n, title: `Step ${n}`, dry: false }));
      const view = live([...working, ...steps, takeOver()]);
      load(images()[0], 480, 600);
      const lay = area(560);
      lay(PARTS);
      sight.look();
      sight.wait(150);
      sight.place({ body: [0, 300], actions: [240, 300], question: [310, 420], picture: [430, 730], screenText: [740, 800] });
      const stepsMore = root.querySelector<HTMLButtonElement>("[data-part=steps-more]");
      expect(stepsMore).not.toBeNull();
      stepsMore!.click();
      sight.wait(2000);
      expect(seen(view)).not.toContain("question");
    });

    it("starts again when the page is hidden while it waits", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      area(560)(PARTS);
      sight.look();
      sight.wait(300);
      sight.setHidden(true);
      sight.wait(1000);
      sight.setHidden(false);
      sight.wait(300);
      expect(seen(view)).toEqual([]);
      sight.wait(200);
      expect(seen(view)).toEqual(["question"]);
    });

    it("counts parts in view together at the same time: one wait for a question that fits", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 300);
      sight.place({ body: [0, 1000], actions: [960, 1000], question: [10, 100], picture: [110, 400], screenText: [410, 500] });
      sight.look();
      expect(buttons()).toEqual(["Skip"]);
      sight.wait(SEEN_AFTER_MS);
      expect(seen(view)).toEqual(["picture", "question", "screenText"]);
      expect(buttons()).toEqual(["Take over", "Skip"]);
    });

    it("needs the top and the bottom of a part taller than the panel each to stay in view", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      const lay = area(560);
      lay(PARTS);
      sight.look();
      sight.dwell();
      // The picture's top was in view long enough; its bottom never was.
      expect(seen(view)).toEqual(["question"]);
      body().scrollTop = 200;
      lay(PARTS);
      sight.wait(SEEN_AFTER_MS - 1);
      expect(seen(view)).toEqual(["question"]);
      sight.wait(1);
      expect(seen(view)).toEqual(["picture", "question"]);
    });

    it("says nothing about scrolling while every part not yet seen is in view and only waiting", () => {
      live([...working, takeOver()]);
      load(images()[0], 480, 300);
      sight.place({ body: [0, 300], actions: [240, 300], question: [10, 60], picture: [70, 180], screenText: [190, 230] });
      sight.look();
      expect(buttons()).toEqual(["Skip"]);
      expect(hint()).toBeNull();
      sight.dwell();
      expect(buttons()).toEqual(["Take over", "Skip"]);
      expect(hint()).toBeNull();
    });

    it("starts from nothing for a new question", () => {
      const view = live([...working, takeOver()]);
      load(images()[0], 480, 600);
      const lay = area(560);
      lay(PARTS);
      sight.look();
      sight.wait(300);
      view.handle({ type: "ui/answer", allow: false });
      view.handle(takeOver({ id: "c2" }));
      load(images()[0], 480, 600);
      lay(PARTS);
      sight.look();
      sight.wait(300);
      expect(view.current().confirm?.id).toBe("c2");
      expect(seen(view)).toEqual([]);
      sight.wait(200);
      expect(seen(view)).toEqual(["question"]);
    });
  });

  describe("an earlier request in the history, while a question is open", () => {
    const LONG = `Open the ledger, ${"find every unpaid invoice from last quarter and mark it, ".repeat(6)}then tell me`;
    const LONG_QUESTION = `${QUESTION}\n${"Only inside the outline. ".repeat(12)}`;
    const followed = (inputs: OverlayInput[]): OverlayInput[] => [
      { type: "ui/open" },
      { type: "ui/submit", task: "t1", text: LONG, at: 0 },
      { type: "done", task: "t1", summary: "Marked 4", steps: 3 },
      { type: "ui/open" },
      { type: "ui/submit", task: "t2", text: "Now click the lit cell", at: 1 },
      // A follow-up stays in the conversation's task.
      { type: "step", task: "t1", n: 1, title: "Watching the window", dry: false },
      ...inputs,
    ];
    const request = (): HTMLElement => root.querySelector("[data-part=turns] .turn-request") as HTMLElement;
    const more = (): HTMLButtonElement | null => root.querySelector<HTMLButtonElement>("[data-part=turn-more]");
    /** jsdom lays nothing out: a folded request is made to report itself cut off, as two lines of a long one are. */
    const cutOff = (node: HTMLElement): void => {
      Object.defineProperty(node, "scrollHeight", { configurable: true, get: () => (node.hasAttribute("data-folded") ? 120 : 40) });
      Object.defineProperty(node, "clientHeight", { configurable: true, get: () => 40 });
    };

    it("is folded to two lines, with Show all to unfold it; the question is never folded", () => {
      const confirm = { type: "confirm", task: "t1", id: "c1", question: LONG_QUESTION, allow: "Take over", preview: PNG } as OverlayInput;
      live(followed([confirm]));
      cutOff(request());
      sight.look();
      expect(request().getAttribute("data-folded")).toBe("true");
      expect(request().textContent).toBe(LONG);
      expect(more()?.textContent).toBe("Show all");
      expect(more()?.getAttribute("aria-expanded")).toBe("false");
      // The question is shown whole, never folded.
      expect(text("[data-part=question]")).toBe(LONG_QUESTION.trim());
      expect(root.querySelector("[data-part=ask] [data-folded]")).toBeNull();
      more()?.click();
      expect(request().hasAttribute("data-folded")).toBe(false);
      expect(more()?.textContent).toBe("Show less");
      expect(more()?.getAttribute("aria-expanded")).toBe("true");
      more()?.click();
      expect(request().getAttribute("data-folded")).toBe("true");
    });

    it("unfolded, makes the panel look again: a part it pushes out does not count as seen", () => {
      // As with Show all steps (from a review): unfolding moves the question with no scroll and no change to the
      // area's size, and the look due at the end of its wait must not find it gone and count it.
      const confirm = { type: "confirm", task: "t1", id: "c1", question: QUESTION, allow: "Take over", preview: PNG } as OverlayInput;
      const view = live(followed([confirm]));
      load(images()[0], 480, 300);
      cutOff(request());
      sight.place({ body: [0, 300], actions: [240, 300], question: [60, 120], picture: [130, 230] });
      sight.look();
      sight.wait(150);
      expect(more()).not.toBeNull();
      sight.place({ body: [0, 300], actions: [240, 300], question: [310, 370], picture: [380, 480] });
      more()!.click();
      sight.wait(2000);
      expect(view.current().confirm?.seen ?? []).not.toContain("question");
    });

    it("offers no Show all for a request that fits in two lines", () => {
      live(followed([{ type: "confirm", task: "t1", id: "c1", question: QUESTION, allow: "Take over", preview: PNG } as OverlayInput]));
      sight.look();
      expect(request().getAttribute("data-folded")).toBe("true");
      expect(more()).toBeNull();
    });

    it("is not folded while no question is open", () => {
      live(followed([{ type: "ui/open" }]));
      sight.look();
      expect(request().hasAttribute("data-folded")).toBe(false);
      expect(more()).toBeNull();
      expect(request().textContent).toBe(LONG);
    });
  });
});

describe("the steps, while a question is open", () => {
  const steps = Array.from({ length: 5 }, (_, i): OverlayInput => ({ type: "step", task: "t1", n: i + 1, title: `Step ${i + 1}`, dry: false }));
  const ask: OverlayInput = { type: "confirm", task: "t1", id: "c1", question: "Take over your mouse and keyboard?", allow: "Take over" } as OverlayInput;
  const shownRows = (): string[] =>
    [...root.querySelectorAll<HTMLElement>("[data-part=steps] li")].filter((row) => !row.hidden).map((row) => row.textContent ?? "");
  const more = (): HTMLButtonElement | null => root.querySelector<HTMLButtonElement>("[data-part=steps-more]:not([hidden])");

  it("are folded to the last one, so the question opens near the top; Show all steps unfolds them", () => {
    // On Linux, Windows and a Mac (12-18) the take-over question opened under the steps, and its picture went below
    // the panel: Take over came only after scrolling or "Show the rest", and recording scripts missed it.
    show(state([...started, ...steps, ask, { type: "ui/open" }]));
    expect(shownRows()).toEqual(["Step 5"]);
    expect(more()?.textContent).toBe("Show all 5 steps");
    expect(more()?.getAttribute("aria-expanded")).toBe("false");
    more()?.click();
    expect(shownRows()).toEqual(["Step 1", "Step 2", "Step 3", "Step 4", "Step 5"]);
    expect(more()?.textContent).toBe("Show less");
    expect(more()?.getAttribute("aria-expanded")).toBe("true");
    more()?.click();
    expect(shownRows()).toEqual(["Step 5"]);
  });

  it("are all shown again once the question is answered, and while none is open", () => {
    show(state([...started, ...steps, { type: "ui/open" }]));
    expect(shownRows()).toHaveLength(5);
    expect(more()).toBeNull();
    show(state([...started, ...steps, ask, { type: "ui/open" }, { type: "ui/answer", allow: false }, { type: "ui/open" }]));
    expect(shownRows()).toHaveLength(5);
    expect(more()).toBeNull();
  });

  it("offer nothing to unfold when there is only one step", () => {
    show(state([...started, steps[0] as OverlayInput, ask, { type: "ui/open" }]));
    expect(shownRows()).toEqual(["Step 1"]);
    expect(more()).toBeNull();
  });
});

describe("an area agreement", () => {
  const busy: OverlayInput = { type: "hands", task: "t1", state: "busy", agreement: "a1" };

  it("shows the stop key on a pill with no buttons, which could not be clicked", () => {
    show(state([...started, { type: "step", task: "t1", n: 1, title: "Clicking", dry: false }, busy]));
    expect(text("[data-part=pill] [data-part=title]")).toBe(HANDS_BUSY);
    expect(HANDS_BUSY).toBe("Clicking in the area: press Esc to stop (moving the mouse also stops it)");
    expect(root.querySelectorAll("[data-part=pill] button")).toHaveLength(0);
  });

  it("shows the question, with its buttons, once one comes", () => {
    show(state([...started, busy, { type: "confirm", task: "t1", id: "c1", question: "Send this reply?", allow: "Send" }]));
    expect(text("[data-part=pill] [data-part=title]")).toBe("Send this reply?");
    expect(button("Send")).toBeDefined();
  });

  it("shows a notice when the bar could not be made clickable again", () => {
    const notice = "Vayun could not be made clickable again: the bar may not take clicks. Restart it if it stays so.";
    show(state([...started, busy, { type: "hands", task: "t1", state: "free", agreement: "a1", notice }]));
    expect(text("[data-part=pill] [data-part=title]")).toBe(notice);
  });

  it("keeps a question's title over that notice, which goes under it", () => {
    const notice = "Vayun could not be made clickable again: the bar may not take clicks. Restart it if it stays so.";
    show(
      state([
        ...started,
        busy,
        { type: "hands", task: "t1", state: "free", agreement: "a1", notice },
        { type: "confirm", task: "t1", id: "c1", question: "Send this reply?", allow: "Send" },
        { type: "ui/close" },
      ]),
    );
    expect(text("[data-part=pill] [data-part=title]")).toBe("Send this reply?");
    expect(text("[data-part=pill] [data-part=meta]")).toBe(notice);
    expect(button("Send")).toBeDefined();
  });
});

describe("looking again without animation frames", () => {
  it("runs once on a timer when no frame comes, and not again when one does", () => {
    const frames: FrameRequestCallback[] = [];
    vi.useFakeTimers();
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      frames.push(callback);
      return frames.length;
    });
    try {
      let runs = 0;
      PAGE_SEEING.later(() => (runs += 1));
      vi.advanceTimersByTime(LOOK_AGAIN_MS - 1);
      expect(runs).toBe(0);
      vi.advanceTimersByTime(1);
      expect(runs).toBe(1);
      frames.forEach((frame) => frame(0));
      expect(runs).toBe(1);

      PAGE_SEEING.later(() => (runs += 1));
      frames.at(-1)?.(0);
      expect(runs).toBe(2);
      vi.advanceTimersByTime(LOOK_AGAIN_MS);
      expect(runs).toBe(2);
    } finally {
      vi.unstubAllGlobals();
      vi.useRealTimers();
    }
  });

  /** Makes the page hidden, or visible, as WebKit does when its window is covered or uncovered. */
  const setPageHidden = (hidden: boolean): void => {
    Object.defineProperty(document, "hidden", { value: hidden, configurable: true });
    Object.defineProperty(document, "visibilityState", { value: hidden ? "hidden" : "visible", configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
  };

  it("does not look on a timer while the page is hidden, and looks once it becomes visible", () => {
    const frames: FrameRequestCallback[] = [];
    vi.useFakeTimers();
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      frames.push(callback);
      return frames.length;
    });
    try {
      setPageHidden(true);
      expect(PAGE_SEEING.hidden?.()).toBe(true);
      let runs = 0;
      PAGE_SEEING.later(() => (runs += 1));
      vi.advanceTimersByTime(LOOK_AGAIN_MS * 50);
      frames.forEach((frame) => frame(0));
      expect(runs).toBe(0);
      // Still hidden: another visibilitychange changes nothing.
      document.dispatchEvent(new Event("visibilitychange"));
      vi.advanceTimersByTime(LOOK_AGAIN_MS);
      expect(runs).toBe(0);
      setPageHidden(false);
      expect(PAGE_SEEING.hidden?.()).toBe(false);
      vi.advanceTimersByTime(LOOK_AGAIN_MS);
      expect(runs).toBe(1);
      // And only once.
      setPageHidden(true);
      setPageHidden(false);
      vi.advanceTimersByTime(LOOK_AGAIN_MS * 2);
      expect(runs).toBe(1);
    } finally {
      Reflect.deleteProperty(document, "hidden");
      Reflect.deleteProperty(document, "visibilityState");
      vi.unstubAllGlobals();
      vi.useRealTimers();
    }
  });

  it("says when the page can be seen again", () => {
    let shown = 0;
    PAGE_SEEING.onShown?.(() => (shown += 1));
    try {
      setPageHidden(true);
      expect(shown).toBe(0);
      setPageHidden(false);
      expect(shown).toBe(1);
    } finally {
      Reflect.deleteProperty(document, "hidden");
      Reflect.deleteProperty(document, "visibilityState");
    }
  });
});

describe("changing course while the task works", () => {
  const working: OverlayInput[] = [...started, { type: "step", task: "t1", n: 1, title: "Typing 30", dry: false }, { type: "ui/open" }];
  const input = (): HTMLTextAreaElement => root.querySelector("[data-part=input]") as HTMLTextAreaElement;
  const note = (): string => (root.querySelector<HTMLElement>("[data-part=steer-note]")?.hidden ? "" : text("[data-part=steer-note]"));
  const rows = (): string[] => [...root.querySelectorAll<HTMLElement>("[data-part=steps] li")].map((row) => row.textContent ?? "");

  it("keeps the input open while it works: Enter or Send sends the words", () => {
    show(state(working));
    expect(input().disabled).toBe(false);
    input().value = "Not 30, make it 20";
    input().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    button("Change").click();
    expect(intents).toEqual([
      { type: "submit", text: "Not 30, make it 20" },
      { type: "submit", text: "Not 30, make it 20" },
    ]);
  });

  it("clears the input as the words go, and says where they are", () => {
    show(state(working));
    input().value = "Not 30, make it 20";
    show(state([...working, { type: "ui/steer", text: "Not 30, make it 20" }]));
    expect(input().value).toBe("");
    expect(note()).toBe("Sending your change…");
    show(state([...working, { type: "ui/steer", text: "Not 30, make it 20" }, { type: "steer", task: "t1", state: "taken" }]));
    expect(note()).toBe("Got it. The agent changes course before its next step.");
  });

  it("shows the instruction among the steps once the agent read it", () => {
    show(
      state([
        ...working,
        { type: "ui/steer", text: "Not 30, make it 20" },
        { type: "steer", task: "t1", state: "taken" },
        { type: "steer", task: "t1", state: "read" },
        { type: "step", task: "t1", n: 2, title: "Typing 20", dry: false },
      ]),
    );
    expect(rows()).toEqual(["Typing 30", "New instruction: Not 30, make it 20", "Typing 20"]);
    expect(root.querySelector("[data-part=steps] li[data-kind=instruction]")?.hasAttribute("data-dry")).toBe(false);
    expect(note()).toBe("The agent has your change.");
  });

  it("says when it is paused that the agent reads it once it goes on", () => {
    show(
      state([
        ...working,
        { type: "paused", task: "t1", reason: "Paused", resumable: true },
        { type: "ui/steer", text: "Not 30" },
        { type: "steer", task: "t1", state: "taken" },
      ]),
    );
    expect(note()).toBe("Got it. The agent reads this once it goes on.");
    expect(button("Resume")).toBeDefined();
  });

  it("gives the words back and says to stop and start again when the agent cannot take them", () => {
    show(state([...working, { type: "ui/steer", text: "Not 30, make it 20" }]));
    show(state([...working, { type: "ui/steer", text: "Not 30, make it 20" }, { type: "steer", task: "t1", state: "not_taken" }]));
    expect(input().value).toBe("Not 30, make it 20");
    expect(note()).toBe("The agent didn't take this change: it can't change course while it works, or it was finishing. Your words are back in the box: stop the task and run them, or send them once it ends.");
  });

  it("gives the words back as a follow-up when the task ended before they reached it", () => {
    show(state([...working, { type: "ui/steer", text: "Not 30" }]));
    show(state([...working, { type: "ui/steer", text: "Not 30" }, { type: "done", task: "t1", summary: "ok", steps: 1 }]));
    expect(input().value).toBe("Not 30");
    expect(input().disabled).toBe(false);
    expect(note()).toBe("The task ended before your change reached it. Press Enter to send it as a follow-up.");
  });

  it("puts given-back words after what was typed since, so the note that they are back is true", () => {
    const since: OverlayInput[] = [...working, { type: "ui/steer", text: "Not 30" }, { type: "ui/typed", text: "and save it" }];
    show(state([...since, { type: "steer", task: "t1", state: "not_taken" }]));
    expect(input().value).toBe("and save it Not 30");
  });

  it("takes the question's buttons away once the words withdrew it", () => {
    const ask: OverlayInput = { type: "confirm", task: "t1", id: "c1", question: "Send the reply?", allow: "Send" };
    show(state([...working, ask, { type: "ui/steer", text: "Not 30" }, { type: "steer", task: "t1", state: "taken" }]));
    expect([...root.querySelectorAll<HTMLElement>("button")].filter((b) => !b.closest("[hidden]")).map((b) => b.textContent?.trim())).not.toContain("Send");
    expect(root.querySelector<HTMLElement>("[data-part=ask]")?.hidden).toBe(true);
  });
});

describe("cloud voice picture switches", () => {
  const box = (part: string): HTMLInputElement => root.querySelector(`[data-part=${part}]`) as HTMLInputElement;
  const panel = (): HTMLElement => root.querySelector("[data-part=cloud-screen]") as HTMLElement;
  const source = (value: string): HTMLButtonElement => root.querySelector(`[data-source=${value}]`) as HTMLButtonElement;
  const cloud = (): HTMLButtonElement => root.querySelector("[data-part=cloud-switch]") as HTMLButtonElement;
  const provider = (value: string): void => {
    source(value).click();
  };

  it("explains the per-sentence pictures, names who gets them and leaves them off by default", () => {
    show(state([{ type: "ui/open" }]));
    expect(panel().hidden).toBe(true); // this computer, the first choice
    provider("gemini");
    expect(panel().hidden).toBe(false);
    expect(panel().textContent).toContain("one small picture of the task's window goes to Gemini");
    provider("qwen");
    expect(panel().hidden).toBe(false);
    expect(box("cloud-screen-task").checked).toBe(false);
    expect(box("cloud-screen-idle").checked).toBe(false);
    expect(panel().textContent).toContain("one small picture of the task's window goes to Qwen");
    expect(panel().textContent).toContain("one picture of your whole screen goes to Qwen");
    provider("gemini");
    expect(panel().textContent).toContain("one picture of your whole screen goes to Gemini");
    provider("openai");
    expect(panel().textContent).toContain("one small picture of the task's window goes to OpenAI");
    expect(panel().textContent).toContain("one picture of your whole screen goes to OpenAI");
    expect((root.querySelector(".cloud-preview") as HTMLElement).hidden).toBe(true); // not the preview's consent
  });

  it("offers GPT-Live as a full voice ear next to the GPT-Live-1.2 preview, and names OpenAI as the destination", () => {
    show(state([{ type: "ui/open" }]));
    expect([...root.querySelectorAll("[data-source]")].map((s) => s.textContent)).toEqual([
      "Dictation", "Gemini", "GPT Realtime", "OpenRouterGPT Realtime", "QwenVoice only", "GPT-Live-1.2Preview",
    ]);
    expect(source("local").getAttribute("aria-pressed")).toBe("true");
    provider("openai");
    box("cloud-screen-task").click();
    expect(cloud().disabled).toBe(false); // no continuous-mic consent needed
    cloud().click();
    expect(intents.at(-1)).toEqual({ type: "toggleLiveVoice", provider: "openai", screen: true, screenIdle: false });
    show(state([{ type: "ui/open" }, { type: "live_voice", voice_provider: "openai", on: true, connected: true, spent_usd: 0.0031, reason: "" }, { type: "voice_listening" }]));
    const note = root.querySelector("[data-part=cloud-note]") as HTMLElement;
    expect(note.textContent).toContain("Speech goes to OpenAI, billed to your OpenAI key");
  });

  it("names both companies that get the speech with OpenRouter, and whose key pays", () => {
    show(state([{ type: "ui/open" }]));
    provider("openrouter");
    expect(panel().textContent).toContain("Speech goes to OpenRouter and OpenAI");
    cloud().click();
    expect(intents.at(-1)).toEqual({ type: "toggleLiveVoice", provider: "openrouter", screen: false, screenIdle: false });
    show(state([{ type: "ui/open" }, { type: "live_voice", voice_provider: "openrouter", on: true, connected: true, spent_usd: 0, reason: "" }, { type: "voice_listening" }]));
    expect(root.querySelector("[data-part=cloud-note]")?.textContent).toContain("Speech goes to OpenRouter and OpenAI, billed to your OpenRouter key, $0.00 so far.");
    expect(root.querySelector("[data-part=cloud-note]")?.textContent).not.toContain("so far. ");
    const on = { type: "live_voice", voice_provider: "openrouter", on: true, connected: true, spent_usd: 0 } as const;
    show(state([{ type: "ui/open" }, { ...on, reason: "" }, { type: "voice_listening" }, { ...on, reason: "Slow network" }]));
    expect(root.querySelector("[data-part=cloud-note]")?.textContent).toContain("so far. Slow network");
  });

  it("keeps GPT-Live off without explicit consent and describes what OpenAI receives and bills", () => {
    show(state([{ type: "ui/open" }]));
    provider("gpt-live");
    const consent = box("cloud-continuous");
    const start = cloud();
    expect(panel().hidden).toBe(false);
    expect(panel().textContent).toContain("all microphone audio to OpenAI");
    expect(panel().textContent).toContain("pauses and short commands");
    expect(panel().textContent).toContain("cannot control your desktop");
    expect(panel().textContent).toContain("stops playback and pauses any running task");
    expect(panel().textContent).toContain("Resume");
    expect(panel().textContent).toContain("60 seconds");
    expect(panel().textContent).toContain("$0.05/min");
    expect(panel().textContent).toContain("$0.07/min");
    expect(panel().textContent).toContain("1 frame per second");
    expect(panel().textContent).not.toContain("Qwen");
    expect(consent.checked).toBe(false);
    expect(box("cloud-screen-task").checked).toBe(false);
    expect(box("cloud-screen-idle").checked).toBe(false);
    box("cloud-screen-idle").click();
    expect(start.disabled).toBe(true);
    start.click();
    expect(intents).toEqual([]);
    consent.click();
    expect(start.disabled).toBe(false);
    start.click();
    expect(intents).toEqual([{ type: "toggleLiveVoice", provider: "gpt-live", continuous: true, screen: false, screenIdle: true }]);
  });

  it("clears microphone consent and both picture choices across providers and in Private mode", () => {
    show(state([{ type: "ui/open" }]));
    provider("qwen");
    box("cloud-screen-idle").click();
    for (const next of ["qwen", "gemini", "private"]) {
      provider("gpt-live");
      expect(cloud().disabled).toBe(true);
      expect(box("cloud-screen-idle").checked).toBe(false);
      for (const part of ["cloud-continuous", "cloud-screen-task", "cloud-screen-idle"]) box(part).click();
      if (next === "private") {
        show(state([{ type: "ui/open" }, { type: "ui/setPreferences", chosen: { defaultView: "pill", sharing: { kind: "app", app: "Mail" } } }]));
        expect(panel().hidden).toBe(true);
        expect(cloud().disabled).toBe(true);
      } else {
        provider(next);
        expect(cloud().disabled).toBe(false);
      }
      for (const part of ["cloud-continuous", "cloud-screen-task", "cloud-screen-idle"]) expect(box(part).checked).toBe(false);
    }
  });

  it("keeps GPT-Live choices fixed and cancellable while opening, then clears them on refusal", () => {
    const open = state([{ type: "ui/open" }]);
    show(open);
    provider("gpt-live");
    box("cloud-continuous").click();
    box("cloud-screen-idle").click();
    cloud().click();
    const opening = reduce(open, { type: "ui/openingVoice", provider: "gpt-live" });
    show(opening);
    expect(source("gemini").disabled).toBe(true);
    expect(box("cloud-continuous").disabled).toBe(true);
    expect(box("cloud-screen-idle").disabled).toBe(true);
    expect(cloud().disabled).toBe(false);
    cloud().click();
    expect(intents.at(-1)).toEqual({ type: "toggleLiveVoice" });
    show(reduce(opening, { type: "live_voice", on: false, connected: false, spent_usd: 0, reason: "Unavailable" }));
    expect(source("gemini").disabled).toBe(false);
    expect(box("cloud-continuous").checked).toBe(false);
    expect(box("cloud-screen-idle").checked).toBe(false);
    expect(cloud().disabled).toBe(true);
  });

  it("disables local dictation while GPT-Live opens and keeps typed tasks available", () => {
    show(state([{ type: "ui/open" }, { type: "ui/openingVoice", provider: "gpt-live" }]));
    expect(button("Microphone").disabled).toBe(true);
    expect(button("Microphone").getAttribute("aria-pressed")).toBe("false");
    const input = box("input");
    expect(input.placeholder).toContain("Wait for GPT-Live");
    expect(input.disabled).toBe(false);
    input.value = "Open Notes";
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(intents).toEqual([{ type: "submit", text: "Open Notes" }]);
  });

  it.each(["close", "private"])("clears GPT-Live permissions on %s even with the panel hidden", (how) => {
    const open = state([{ type: "ui/open" }]);
    show(open);
    provider("gpt-live");
    const parts = ["cloud-continuous", "cloud-screen-task", "cloud-screen-idle"];
    for (const part of parts) box(part).click();
    const running = state(started);
    show({ ...running, view: "panel" });
    expect(cloud().disabled).toBe(true);
    for (const part of parts) expect(box(part).disabled).toBe(true);
    show(how === "close" ? initialState() : { ...running, view: "pill", sharing: { kind: "app", app: "Mail" } });
    show(open);
    expect(cloud().disabled).toBe(true);
    for (const part of parts) expect(box(part).checked).toBe(false);
  });

  it("shows a GPT-Live reservation, locks consent during use and requires fresh consent for a new session", () => {
    show(state([{ type: "ui/open" }]));
    provider("gpt-live");
    box("cloud-continuous").click();
    box("cloud-screen-task").click();
    const waiting = state([{ type: "ui/open" },
      { type: "live_voice", voice_provider: "gpt-live", on: true, connected: false, spent_usd: 0.07, reason: "" },
      { type: "voice_listening" }]);
    show(waiting);
    expect(text("[data-part=cloud-note]")).toContain("Connecting to OpenAI");
    expect(root.querySelector("[data-part=input]")?.getAttribute("placeholder")).toContain("Wait for GPT-Live");
    show({ ...waiting, liveVoice: { ...waiting.liveVoice, note: "Connecting to GPT-Live…" } });
    expect(text("[data-part=cloud-note]").match(/Connecting/g)).toHaveLength(1);
    const on = reduce(waiting, { type: "live_voice", voice_provider: "gpt-live", on: true, connected: true, spent_usd: 0.07, reason: "" });
    show(on);
    expect(text("[data-part=cloud-note]")).toContain("OpenAI");
    expect(root.querySelector("[data-part=input]")?.getAttribute("placeholder")).toContain("Talk to GPT-Live");
    expect(text("[data-part=cloud-note]")).toContain("$0.07 reserved");
    expect(text("[data-part=cloud-note]")).not.toContain("so far");
    expect(box("cloud-continuous").disabled).toBe(true);
    expect(box("cloud-screen-task").disabled).toBe(true);
    expect(cloud().disabled).toBe(false);
    cloud().click();
    expect(intents.at(-1)).toEqual({ type: "toggleLiveVoice" });
    show(reduce(on, { type: "live_voice", on: false, connected: false, spent_usd: 0.07, reason: "Session ended" }));
    expect(box("cloud-continuous").checked).toBe(false);
    expect(box("cloud-screen-task").checked).toBe(false);
    expect(cloud().disabled).toBe(true);
  });

  it("go with the switch's click as ticked, for Gemini as for Qwen", () => {
    show(state([{ type: "ui/open" }]));
    provider("gemini");
    cloud().click();
    expect(intents.at(-1)).toEqual({ type: "toggleLiveVoice", provider: "gemini", screen: false, screenIdle: false });
    provider("qwen");
    cloud().click();
    expect(intents.at(-1)).toEqual({ type: "toggleLiveVoice", provider: "qwen", screen: false, screenIdle: false });
    box("cloud-screen-idle").click();
    cloud().click();
    expect(intents.at(-1)).toEqual({ type: "toggleLiveVoice", provider: "qwen", screen: false, screenIdle: true });
  });

  it("are hidden and cleared in Private mode, and fixed while voice is on", () => {
    show(state([{ type: "ui/open" }]));
    provider("qwen");
    box("cloud-screen-task").click();
    show(state([{ type: "ui/setPreferences", chosen: { defaultView: "pill", sharing: { kind: "app", app: "Mail" } } },
      { type: "ui/open" }]));
    expect(panel().hidden).toBe(true);
    expect(box("cloud-screen-task").checked).toBe(false);
    show(state([{ type: "ui/open" },
      { type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" }]));
    expect(panel().hidden).toBe(false);
    expect(box("cloud-screen-task").disabled).toBe(true);
    expect(box("cloud-screen-idle").disabled).toBe(true);
  });
});

describe("the request cloud voice queued", () => {
  it("shows the next request with its count, and its button cancels the queue", () => {
    const on = state([{ type: "ui/open" }, { type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" }, { type: "voice_listening" }]);
    show(on);
    expect(root.querySelector("[data-part=cloud-next]")?.hasAttribute("hidden")).toBe(true);
    show(reduce(on, { type: "voice_queue", text: "<b>open notes</b>", count: 3 }));
    expect(text("[data-part=cloud-next]")).toContain("Next: <b>open notes</b> (+2)");
    show(reduce(on, { type: "voice_queue", text: "OPEN MY NOTES", count: 1 }));
    expect(text("[data-part=cloud-next]")).toMatch(/^Next: Open my notes(?! \()/);
    expect(root.querySelector("[data-part=cloud-next] b")).toBeNull();
    (root.querySelector("[aria-label='Cancel next request']") as HTMLElement).click();
    expect(intents.at(-1)).toEqual({ type: "cancelVoiceQueue" });
  });
});

describe("how a task ended", () => {
  const pill = (): HTMLElement => root.querySelector("[data-part=pill]") as HTMLElement;
  const settle: OverlayInput = { type: "ui/settle" };
  const done: OverlayInput = { type: "done", task: "t1", summary: "Sent the report to Mara\nand saved a copy", steps: 2 };
  const failed: OverlayInput = { type: "failed", task: "t1", reason: "Couldn't find Export", detail: "nothing changed" };

  it("turns the pill green with the result's first line, then settles to the plain done pill", () => {
    show(state([...started, done]));
    expect(pill().dataset).toMatchObject({ outcome: "done", fresh: "true" });
    expect(text("[data-part=title]")).toBe("Sent the report to Mara");
    expect(root.querySelector(".dot")?.getAttribute("data-tone")).toBe("green");
    show(state([...started, done, settle]));
    expect(pill().dataset["outcome"]).toBe("done");
    expect(pill().hasAttribute("data-fresh")).toBe(false);
    expect(text("[data-part=title]")).toBe("Sent the report to Mara");
  });

  it("marks a failure in its own colour with the reason and Retry, and keeps it after settling", () => {
    show(state([...started, failed, settle]));
    expect(pill().dataset["outcome"]).toBe("failed");
    expect(text("[data-part=title]")).toBe("Couldn't find Export");
    expect(text("[data-part=meta]")).toBe("nothing changed");
    button("Retry").click();
    expect(intents).toEqual([{ type: "retry" }]);
  });

  it("offers a follow-up by name after a failure", () => {
    show(state([...started, failed]));
    button("Follow up").click();
    expect(intents).toEqual([{ type: "open" }]);
  });

  it("offers no follow-up where Private mode held the request back: no task ran", () => {
    show({ ...state([...started, failed]), task: null });
    expect([...pill().querySelectorAll("button")].map((b) => b.getAttribute("aria-label") ?? b.textContent)).toEqual(["Retry", "Expand", "Dismiss"]);
  });

  it("offers no follow-up to another agent's stopped task, whose words are not kept", () => {
    show(state([{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "Export the ledger", at: 0, fromAgent: true }, { type: "ui/stop" }]));
    expect([...pill().querySelectorAll("button")].map((b) => b.getAttribute("aria-label") ?? b.textContent)).toEqual(["Dismiss"]);
  });

  it("asks for a follow-up in the prompt opened after a stop", () => {
    show(state([...started, { type: "ui/stop" }, { type: "ui/open" }]));
    expect(root.querySelector("textarea")?.placeholder).toMatch(/follow.up/i);
  });

  it("says Stopped in a neutral pill with Follow up and Dismiss", () => {
    show(state([...started, { type: "ui/stop" }]));
    expect(pill().dataset).toMatchObject({ outcome: "stopped", fresh: "true" });
    expect(text("[data-part=title]")).toBe("Stopped");
    expect(root.querySelector(".dot")?.getAttribute("data-tone")).toBe("grey");
    expect([...pill().querySelectorAll("button")].map((b) => b.getAttribute("aria-label") ?? b.textContent)).toEqual(["Follow up", "Dismiss"]);
  });

  it("marks the panel's result the same way when the panel is open", () => {
    show(state([...started, { type: "ui/open" }, done]));
    expect((root.querySelector(".result") as HTMLElement).dataset).toMatchObject({ outcome: "done", fresh: "true" });
  });

  it("leaves a running task unmarked", () => {
    show(state([...started, { type: "step", task: "t1", n: 1, title: "Reading the window", dry: false }]));
    expect(pill().hasAttribute("data-outcome")).toBe(false);
  });
});

describe("what cloud voice does now", () => {
  const voice: OverlayInput[] = [
    { type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" }, { type: "voice_listening" }];
  const activity = (state: "listening" | "hearing" | "thinking" | "speaking", text = "", resumes = false): OverlayInput =>
    ({ type: "voice_activity", state, text, resumes });
  const open: OverlayInput[] = [{ type: "ui/open" }, ...voice];
  const working: OverlayInput[] = [...started, ...voice, { type: "step", task: "t1", n: 1, title: "Typing", dry: false }, { type: "ui/close" }];
  const part = (name: string): HTMLElement => root.querySelector(`[data-part=${name}]`) as HTMLElement;
  const badge = (): string => text("[data-part=cloud-badge]");
  const title = (): string => text("[data-part=pill] [data-part=title]");
  const paused = (reason: string): OverlayInput => ({ type: "paused", task: "t1", reason, resumable: true });

  it.each([["listening", "Listening"], ["hearing", "Hearing you"], ["thinking", "Heard you"], ["speaking", "Speaking"]] as const)(
    "names %s on the badge: short on the pill, where the step needs the room", (now, words) => {
      show(state([...open, activity(now)]));
      expect(badge()).toBe(`Cloud voice: ${words.toLowerCase()}`);
      show(state([...working, activity(now)]));
      expect([badge(), title()]).toEqual([words, "Typing"]);
      expect(part("cloud-badge").title).toBe("Cloud voice on");
    });

  it("shows the words in the empty box as they are heard", () => {
    show(state([...open, activity("hearing", "open the calc")]));
    expect(root.querySelector("textarea")?.placeholder).toBe("open the calc");
    show(state([...open, activity("hearing", "open the calc"), activity("thinking")]));
    expect(root.querySelector("textarea")?.placeholder).toBe("Speak or type. Speak over a reply to interrupt.");
  });

  it("shows the recognizer's capitals as a sentence, in the box, on the bar and in the panel", () => {
    show(state([...open, activity("hearing", "OPEN THE CALCULATOR")]));
    expect(root.querySelector("textarea")?.placeholder).toBe("Open the calculator");
    show(state([...working, paused("Holding…"), activity("hearing", "NO THE OTHER ONE")]));
    expect(title()).toBe("“No the other one”");
    show(state([{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "GO TO MY CALENDAR", at: 0 }, { type: "thinking", task: "t1" }, { type: "ui/open" }]));
    expect(text("[data-part=request]")).toBe("Go to my calendar");
  });

  it("shows the last change said or typed while it thinks, unless the agent refused it", () => {
    const changed: OverlayInput[] = [...started, { type: "ui/steer", text: "Actually open\nthe calculator" }, { type: "ui/close" }];
    show(state(changed));
    expect(title()).toBe("Thinking: Actually open the calculator");
    show(state([...changed, { type: "steer", task: "t1", state: "not_taken" }]));
    expect(title()).toBe("Thinking: Export this report");
    show(state([
      ...changed, { type: "steer", task: "t1", state: "taken" },
      { type: "ui/steer", text: "Close it" }, { type: "steer", task: "t1", state: "not_taken" },
    ]));
    expect(title()).toBe("Thinking: Actually open the calculator");
    show({ ...state(started), request: "OPEN THE CALCULATOR" });
    expect(title()).toBe("Thinking: Open the calculator");
    show({ ...state(started), request: "" });
    expect(title()).toBe("Thinking");
  });

  it("says on the pill that nothing listens while a task runs without cloud voice", () => {
    const step: OverlayInput = { type: "step", task: "t1", n: 1, title: "Typing", dry: false };
    for (const inputs of [started, [...started, step]]) {
      show(state(inputs));
      expect(badge()).toBe("Not listening");
      expect(part("cloud-badge").hidden).toBe(false);
      expect(part("cloud-badge").title).toBe("Voice is not listening while this task runs. Expand the bar to type a change.");
      expect(part("cloud-badge").dataset["voice"]).toBe("off");
    }
  });

  it("does not say so once cloud voice listens or starts, or the task is over", () => {
    show(state([...working, activity("listening")]));
    expect(badge()).toBe("Listening");
    expect(part("cloud-badge").dataset["voice"]).toBe("listening");
    for (const next of [{ type: "ui/openingVoice", provider: "gemini" }, { type: "done", task: "t1", summary: "Done" }] as OverlayInput[]) {
      show(state([...started, next]));
      expect(part("cloud-badge").hidden).toBe(true);
    }
  });

  it("leaves the room to a pause reason, a question and the click-through notice", () => {
    for (const next of [
      paused("You are using the window the agent needs"),
      { type: "confirm", task: "t1", id: "c1", question: "Send it?", allow: "Send" },
      { type: "hands", task: "t1", state: "busy", agreement: "a1", until_ms: 1 },
      { type: "hands", task: "t1", state: "free", agreement: "a1", notice: "The bar may not take clicks" },
    ] as OverlayInput[]) {
      show(state([...started, next]));
      expect(part("cloud-badge").hidden).toBe(true);
    }
  });

  it("shows the words over a held task, and keeps Resume and Stop", () => {
    show(state([...working, paused("Holding…"), activity("hearing", "no, the other one")]));
    expect(title()).toBe("“no, the other one”");
    show(state([...working, paused("Holding…"), activity("hearing", "no, use the second row of the table instead please")]));
    expect(title()).toBe("“…row of the table instead please”");
    expect(button("Resume")).toBeDefined();
    expect(button("Stop")).toBeDefined();
  });

  it("shows a sentence that just fits whole, and the hold itself before any word is heard", () => {
    const fits = "x".repeat(32);
    show(state([...working, paused("Holding…"), activity("hearing", fits)]));
    expect(title()).toBe(`“${fits}”`);
    show(state([...working, paused("Holding…"), activity("hearing")]));
    expect(title()).toBe("Holding…");
  });

  it("keeps the words in sight when they start the task before the sentence ends", () => {
    for (const steps of [[], [{ type: "step", task: "t1", n: 1, title: "Opening it", dry: false } as OverlayInput]]) {
      const early: OverlayInput[] = [...started, ...voice, ...steps, { type: "ui/close" }];
      show(state([...early, activity("hearing", "open the calculator and")]));
      expect(title()).toBe("“open the calculator and”");
      expect(root.querySelector("[data-part=pill]")?.getAttribute("aria-live")).toBe("off");
      show(state([...early, activity("thinking")]));
      expect(title()).toBe(steps.length === 0 ? "Thinking: Export this report" : "Opening it");
      expect(root.querySelector("[data-part=pill]")?.hasAttribute("aria-live")).toBe(false);
    }
  });

  it("says a step is under way when it has no title, and keeps an empty one empty", () => {
    const now = state(working);
    show({ ...now, step: null });
    expect(title()).toBe("Working");
    show(state([...working, { type: "step", task: "t1", n: 2, title: "", dry: false }]));
    expect(title()).toBe("");
  });

  it("promises nothing about a pause until the sentence is decided", () => {
    show(state([...working, paused("Paused by voice"), activity("thinking")]));
    expect(title()).toBe("Paused by voice");
  });

  it("knows the reasons the bridge gives for its own holds", () => {
    const fixtures = readFileSync(resolve(__dirname, "../protocol/fixtures.jsonl"), "utf8");
    for (const reason of [SPEAKING_HOLD, VOICE_PAUSE]) expect(fixtures).toContain(`"reason":"${reason}"`);
  });

  it("says how to go on from a pause by voice, and only what works", () => {
    show(state([...working, paused("Paused by voice"), activity("listening", "", true)]));
    expect(title()).toBe("Paused. Say “continue” or press Resume");
    show(state([...working, paused("Paused by voice"), activity("listening", "", false)]));
    expect(title()).toBe("Paused. Repeat your change, or Resume");
    show(state([...started, ...voice, { type: "ui/open" }, paused("Paused by voice"), activity("listening", "", true)]));
    expect(text(".question")).toBe("Paused. Say “continue” or press Resume");
  });

  it("leaves another pause its own reason, also while the person speaks", () => {
    show(state([...working, paused("Paused: you moved the mouse"), activity("hearing", "go on")]));
    expect(title()).toBe("Paused: you moved the mouse");
  });

  it("drops the last state when voice goes off", () => {
    const off: OverlayInput = { type: "live_voice", on: false, connected: false, spent_usd: 0, reason: "" };
    const after = state([...open, activity("speaking"), off, activity("listening"), ...voice]);
    show(after);
    expect(badge()).toBe("Cloud voice on");
  });

  it("says voice went off with a stopped task", () => {
    show(state([...working, { type: "stopped", task: "t1" }]));
    expect(title()).toBe("Stopped. Cloud voice is off");
    expect(part("cloud-badge").hidden).toBe(true);
    show(state([...started, { type: "stopped", task: "t1" }]));
    expect(title()).toBe("Stopped");
  });
});

describe("the voice alert on the pill", () => {
  const voiceOn: OverlayInput = { type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" };
  const words = "Didn't get that request: say it again";
  const alert: OverlayInput = { type: "voice_alert", text: words };
  const working: OverlayInput[] = [...started, { type: "step", task: "t1", n: 1, title: "Typing the reply", dry: false }, { type: "ui/close" }];

  it("shows over the step, and still after voice_listening and live_voice, until it expires", () => {
    const alerted = state([...working, voiceOn, alert, { type: "voice_listening" }, voiceOn]);
    show(alerted);
    expect(text("[data-part=pill] [data-part=title]")).toBe(words);
    show(reduce(alerted, { type: "ui/voiceAlertExpired", text: words }));
    expect(text("[data-part=pill] [data-part=title]")).toBe("Typing the reply");
  });

  it("keeps Resume when paused", () => {
    show(state([...working, voiceOn, { type: "paused", task: "t1", reason: "Paused", resumable: true }, alert]));
    expect(text("[data-part=pill] [data-part=title]")).toBe(words);
    expect(button("Resume")).toBeDefined();
  });

  it("goes under a question's title", () => {
    show(state([...working, voiceOn, { type: "confirm", task: "t1", id: "c1", question: "Send this reply?", allow: "Send" },
      { type: "ui/close" }, alert]));
    expect(text("[data-part=pill] [data-part=title]")).toBe("Send this reply?");
    expect(text("[data-part=pill] [data-part=meta]")).toBe(words);
    expect(button("Send")).toBeDefined();
  });

  it("gives way to a failed restore notice", () => {
    const notice = "Vayun could not be made clickable again: the bar may not take clicks. Restart it if it stays so.";
    show(state([...working, voiceOn, alert, { type: "hands", task: "t1", state: "free", agreement: "a1", notice }]));
    expect(text("[data-part=pill] [data-part=title]")).toBe(notice);
  });

  it("is not shown while cloud voice is off", () => {
    show(state([...working, alert]));
    expect(text("[data-part=pill] [data-part=title]")).toBe("Typing the reply");
  });
});

describe("the request box", () => {
  const box = (): HTMLTextAreaElement => root.querySelector("[data-part=input]") as HTMLTextAreaElement;
  const press = (init: KeyboardEventInit): KeyboardEvent => {
    const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
    box().dispatchEvent(event);
    return event;
  };
  /** jsdom lays nothing out: 24 px a line, as the page would report. */
  const layOut = (): void =>
    void Object.defineProperty(box(), "scrollHeight", { configurable: true, get: () => 24 * box().value.split("\n").length });

  it("grows with what is typed and shrinks once it is sent", () => {
    const open = state([{ type: "ui/open" }]);
    show(open);
    layOut();
    box().value = "one\ntwo\nthree";
    box().dispatchEvent(new Event("input"));
    expect(box().style.height).toBe("72px");
    show(reduce(open, { type: "ui/submit", task: "t1", text: "one", at: 0 }));
    show({ ...state(started), view: "panel" });
    expect(box().style.height).toBe("24px");
  });

  it("grows with words heard and with words given back", () => {
    show(state([{ type: "ui/open" }]));
    layOut();
    show(state([{ type: "ui/open" }, { type: "heard", task: "", text: "one\ntwo", final: false }]));
    expect(box().style.height).toBe("48px");
    const sent: OverlayInput[] = [...started, { type: "ui/open" }, { type: "ui/steer", text: "a\nb\nc" }];
    show(state(sent));
    expect(box().style.height).toBe("24px");
    show(state([...sent, { type: "steer", task: "t1", state: "not_taken" }]));
    expect(box().style.height).toBe("72px");
  });

  it("sends on Enter without adding a line, and leaves Shift+Enter to add one", () => {
    show(state([{ type: "ui/open" }]));
    box().value = "Sort it";
    expect(press({ key: "Enter", shiftKey: true }).defaultPrevented).toBe(false);
    expect(intents).toEqual([]);
    expect(press({ key: "Enter" }).defaultPrevented).toBe(true);
    expect(intents).toEqual([{ type: "submit", text: "Sort it" }]);
  });
});

describe("the mode buttons", () => {
  const modes = (): HTMLButtonElement[] => [...root.querySelectorAll<HTMLButtonElement>("[aria-label=Mode] button")];
  const go = (): string => text("[data-part=run]");

  it("name what the main button will do", () => {
    const shown = (["act", "background", "dry", "guide"] as const).map((mode) => {
      show(state([{ type: "ui/open" }, { type: "ui/setMode", mode }]));
      return go();
    });
    expect(shown).toEqual(["Run", "Run", "Plan", "Guide me"]);
  });

  it("stay in sight but cannot be pressed while a task runs", () => {
    show(state([...started, { type: "ui/open" }]));
    expect(modes().every((b) => b.disabled && b.closest("[hidden]") === null)).toBe(true);
    expect(go()).toBe("Change");
    show(state([...started, { type: "ui/open" }, { type: "done", task: "t1", summary: "ok", steps: 1 }]));
    expect(modes().some((b) => b.disabled)).toBe(false);
  });

  it("keep the whole explanation of Background on hover", () => {
    show(state([{ type: "ui/open" }]));
    expect(button("Background").title).toContain("Your mouse and keyboard pause it only during a step that takes them over.");
  });
});

describe("a dry run's result", () => {
  const dry: OverlayInput[] = [
    { type: "ui/open" },
    { type: "ui/setMode", mode: "dry" },
    { type: "ui/submit", task: "t1", text: "Export this report", at: 0 },
    { type: "step", task: "t1", n: 1, title: "Reading the window", dry: false },
    { type: "step", task: "t1", n: 2, title: "Clicking Export", dry: true },
    { type: "ui/open" },
  ];
  const done: OverlayInput = { type: "done", task: "t1", summary: "Export is top right.", steps: 2 };
  const labels = (): string[] => [...root.querySelectorAll(".result button")].map((b) => b.textContent || (b.getAttribute("aria-label") ?? ""));

  it("offers to run it for real", () => {
    show(state([...dry, done]));
    expect(labels()).toEqual(["Run it for real", "Dismiss"]);
    button("Run it for real").click();
    expect(intents).toEqual([{ type: "runForReal" }]);
  });

  it("is not offered after a real task, a failed plan or a follow-up, whose request makes no sense alone", () => {
    const step: OverlayInput = { type: "step", task: "t1", n: 1, title: "Clicking Export", dry: false };
    show(state([...started, step, { type: "ui/open" }, done]));
    expect(labels()).toEqual(["Dismiss"]);
    show(state([...dry, { type: "failed", task: "t1", reason: "no", detail: "" }]));
    expect(labels()).not.toContain("Run it for real");
    const again: OverlayInput[] = [...dry, done, { type: "ui/submit", task: "t2", text: "And the next one", at: 0 }];
    show(state([...again, { type: "step", task: "t1", n: 1, title: "Clicking Next", dry: true }, { type: "ui/open" }, done]));
    expect(labels()).toEqual(["Dismiss"]);
  });
});

describe("the Voice drawer", () => {
  const part = (name: string): HTMLElement => root.querySelector(`[data-part=${name}]`) as HTMLElement;
  const voiceOn: OverlayInput = { type: "live_voice", voice_provider: "gemini", on: true, connected: true, spent_usd: 0, reason: "" };
  const open: OverlayInput[] = [{ type: "ui/open" }, { type: "ui/toggleDrawer", drawer: "voice" }];

  it("keeps the voice choices out of the bar until its button opens it", () => {
    show(state([{ type: "ui/open" }]));
    expect(part("voice-drawer").hidden).toBe(true);
    expect(button("Voice").getAttribute("aria-expanded")).toBe("false");
    button("Voice").click();
    expect(intents).toEqual([{ type: "toggleDrawer", drawer: "voice" }]);
    show(state(open));
    expect(part("voice-drawer").hidden).toBe(false);
    expect(button("Voice").getAttribute("aria-expanded")).toBe("true");
  });

  it.each([
    ["the Mac's own recogniser", { available: true, onDevice: true }, "Your words appear in the box as you speak. They are turned into text on this Mac."],
    ["another recogniser", { available: true }, "Your words appear in the box as you speak. The system's speech recognition may send your audio to its maker, such as Microsoft on Windows."],
    ["none, with a reason", { available: false, reason: "Dictation is off in System Settings" }, "Dictation is off in System Settings"],
    ["none", { available: false }, "Voice is not available here"],
  ])("says where dictation is turned into text: %s", (_name, voice, words) => {
    root = document.createElement("div");
    show = createView(root, () => {}, () => NO_KEY_LABELS, voice, noHistory);
    show(state(open));
    expect(text("[data-source=local]")).toBe("Dictation");
    expect(text("[data-part=voice-local] p")).toBe(words);
  });

  it("asks again for the GPT-Live preview after every session, also one that failed to start", () => {
    const talking = { ...voiceOn, voice_provider: "gpt-live" } as OverlayInput;
    for (const during of [talking, { type: "ui/openingVoice", provider: "gpt-live" } as OverlayInput]) {
      show(state(open));
      (root.querySelector("[data-source=gpt-live]") as HTMLButtonElement).click();
      part("cloud-screen-idle").click();
      show(state([...open, during]));
      expect((part("cloud-screen-idle") as HTMLInputElement).checked).toBe(true);
      show(state(open));
      expect((part("cloud-screen-idle") as HTMLInputElement).checked).toBe(false);
    }
  });

  it("has no switch for dictation", () => {
    show(state(open));
    expect(part("voice-local").hidden).toBe(false);
    expect(part("cloud-switch").hidden).toBe(true);
    (root.querySelector("[data-source=qwen]") as HTMLButtonElement).click();
    expect(part("voice-local").hidden).toBe(true);
    expect(text("[data-part=voice-billing]")).toBe("Left on, it listens whenever you open the bar. Billed to your DashScope key. Speak over a reply to interrupt. Silent screen tasks are unavailable.");
    expect(text("[data-part=cloud-switch]")).toBe("Turn on cloud voice");
  });

  it("shows cloud voice is on, where speech goes and a way to turn it off with the drawer closed", () => {
    show(state([{ type: "ui/open" }, voiceOn, { type: "voice_listening" }]));
    expect(part("voice-drawer").hidden).toBe(true);
    expect(part("cloud-badge").hidden).toBe(false);
    expect(text("[data-part=cloud-badge]")).toBe("Cloud voice on");
    expect(text("[data-part=cloud-note]")).toContain("Speech goes to Gemini");
    expect(text("[data-part=cloud-off]")).toBe("Turn off");
    part("cloud-off").click();
    expect(intents).toEqual([{ type: "toggleLiveVoice" }]);
  });

  it.each(["gemini", "gpt-live"] as const)("lets the person cancel while %s starts", (provider) => {
    show(state([{ type: "ui/open" }, { type: "ui/openingVoice", provider }]));
    expect(text("[data-part=cloud-off]")).toBe("Cancel");
    expect(part("cloud-status").hidden).toBe(false);
    expect(text("[data-part=cloud-note]")).toBe(`Starting cloud voice with ${provider === "gemini" ? "Gemini" : "OpenAI"}.`);
    part("cloud-off").click();
    expect(intents).toEqual([{ type: "toggleLiveVoice" }]);
  });

  it("says when a choice could not be saved, also with the drawer closed", () => {
    show({ ...state([{ type: "ui/open" }]), unsaved: "The disk is full" });
    expect(part("voice-drawer").hidden).toBe(true);
    expect([part("cloud-status").hidden, text("[data-part=cloud-note]")]).toEqual([false, "Your choice was not saved: The disk is full"]);
  });

  it("shows why cloud voice went off, without a button to turn it off again", () => {
    show(state([{ type: "ui/open" }, voiceOn, { ...voiceOn, on: false, connected: false, reason: "No key" }]));
    expect(text("[data-part=cloud-note]")).toBe("No key");
    expect(part("cloud-status").hidden).toBe(false);
    show(state([{ type: "ui/open" }]));
    expect(part("cloud-status").hidden).toBe(true);
    expect(part("cloud-off").hidden).toBe(true);
    expect(part("cloud-badge").hidden).toBe(true);
  });

  it("shows the provider in use, and keeps what was ticked for it while it is on", () => {
    show(state(open));
    show(state([...open, voiceOn]));
    expect(root.querySelector("[data-source=gemini]")?.getAttribute("aria-pressed")).toBe("true");
    expect(text("[data-part=cloud-switch]")).toBe("Turn off cloud voice");
    show(state(open));
    part("cloud-screen-task").click();
    const { provider, pictures } = intents.at(-1) as Extract<Intent, { type: "keepPictures" }>;
    show(state([...open, { type: "ui/keepPictures", provider, pictures }, voiceOn]));
    expect((part("cloud-screen-task") as HTMLInputElement).checked).toBe(true);
  });

  it("offers no cloud source in Private mode and says why", () => {
    show(state(open));
    expect(part("voice-private").hidden).toBe(true);
    show(state([...open, { type: "ui/setPreferences", chosen: { defaultView: "pill", sharing: { kind: "app", app: "Mail" } } }]));
    expect(part("voice-private").hidden).toBe(false);
    expect(text("[data-part=voice-private]")).toBe("Cloud voice is off in Private mode");
    expect([...root.querySelectorAll<HTMLButtonElement>("[data-source]")].every((b) => b.disabled)).toBe(true);
  });
});

describe("the History drawer", () => {
  const NOW = new Date(2026, 9, 14, 12, 0).getTime();
  const long = "Rename the screenshots on my Desktop by date\nand move them into a folder";
  const entry = (over: Partial<HistoryItem>): HistoryItem => ({
    atMs: NOW, request: long, mode: "act", outcome: "done", summary: "Renamed 14 files.", steps: 9, durationMs: 72_000, ...over,
  });
  const open: OverlayInput[] = [{ type: "ui/open" }, { type: "ui/toggleDrawer", drawer: "history" }];
  const rows = (): HTMLElement[] => [...root.querySelectorAll<HTMLElement>("[data-part=history-drawer] li")];
  const head = (row: number): HTMLButtonElement => rows()[row]?.querySelector("button") as HTMLButtonElement;
  const opened = (): boolean[] => rows().map((_, i) => head(i).getAttribute("aria-expanded") === "true");
  const settle = async (): Promise<void> => void (await new Promise((done) => setTimeout(done, 0)));
  let read: ReturnType<typeof vi.fn<() => Promise<HistoryItem[]>>>;

  beforeEach(() => {
    read = vi.fn(async () => [entry({}), entry({ request: "Fill in the form", outcome: "stopped", summary: "", mode: "dry", steps: 1, durationMs: null })]);
    show = createView(root, (intent) => intents.push(intent), () => NO_KEY_LABELS, true, read);
  });

  it("shows a spoken request as a sentence, and keeps the words as they came to run again", async () => {
    read.mockResolvedValue([entry({ request: "GO TO MY CALENDAR" })]);
    show(state(open));
    await settle();
    expect(root.querySelector(".past-request")?.textContent).toBe("Go to my calendar");
    head(0).click();
    (root.querySelector(".past-reuse") as HTMLElement).click();
    expect(JSON.stringify(intents.at(-1))).toContain("GO TO MY CALENDAR");
  });

  it("reads the finished tasks each time it opens, not while it stays open", async () => {
    show(state([{ type: "ui/open" }]));
    expect(read).not.toHaveBeenCalled();
    show(state(open));
    show(state([...open, { type: "ui/toggleMic" }]));
    await settle();
    expect(read).toHaveBeenCalledTimes(1);
    expect(rows().map((row) => row.querySelector(".past-request")?.textContent)).toEqual([long, "Fill in the form"]);
    show(state([{ type: "ui/open" }]));
    show(state(open));
    await settle();
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("opens one task at a time, with its whole request, how it ended and what it took", async () => {
    show(state(open));
    await settle();
    expect(opened()).toEqual([false, false]);
    head(0).click();
    expect(opened()).toEqual([true, false]);
    expect(rows()[0]?.querySelector(".past-summary")?.textContent).toBe("Renamed 14 files.");
    expect(rows()[0]?.querySelector(".past-meta")?.textContent).toBe("Act · 9 steps · 1m 12s");
    head(1).click();
    expect(opened()).toEqual([false, true]);
    expect(rows()[1]?.querySelector(".past-summary")?.textContent).toBe("stopped");
    expect(rows()[1]?.querySelector(".past-meta")?.textContent).toBe("Dry run · 1 step");
    head(1).click();
    expect(opened()).toEqual([false, false]);
  });

  it("puts a past request back in the box to edit, and runs nothing", async () => {
    const typing: OverlayInput[] = [...open, { type: "ui/typed", text: "half typed" }];
    show(state(typing));
    await settle();
    rows()[0]?.querySelector<HTMLButtonElement>(".past-reuse")?.click();
    show(state([...typing, { type: "ui/reuse", text: long }]));
    expect(root.querySelector("textarea")?.value).toBe(long);
    expect(document.activeElement).toBe(root.querySelector("textarea"));
    expect(intents).toEqual([{ type: "reuse", text: long }]);
  });

  it("does not offer a past request while a task runs", async () => {
    show(state([...started, ...open]));
    await settle();
    expect(rows()[0]?.querySelector<HTMLButtonElement>(".past-reuse")?.disabled).toBe(true);
  });

  it("says when there is nothing, and when the history cannot be read", async () => {
    read.mockResolvedValueOnce([]);
    show(state(open));
    await settle();
    expect(text("[data-part=history-drawer]")).toBe("No finished tasks yet.");
    show(state([{ type: "ui/open" }]));
    read.mockRejectedValueOnce(new Error("disk"));
    show(state(open));
    await settle();
    expect(text("[data-part=history-drawer]")).toBe("The history could not be read: disk");
  });

  it("reads them again when a task ends while it is open, after the task was kept", async () => {
    const order: string[] = [];
    read.mockImplementation(async () => (order.push("read"), [entry({})]));
    show(state([{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "One", at: 0 }, { type: "ui/open" }, { type: "ui/toggleDrawer", drawer: "history" }]));
    await settle();
    order.length = 0;
    show(state([{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "One", at: 0 }, { type: "ui/open" }, { type: "ui/toggleDrawer", drawer: "history" }, { type: "done", task: "t1", summary: "Done.", steps: 1 }]));
    order.push("kept");
    await settle();
    expect(order).toEqual(["kept", "read"]);
  });

  it.each(["opened", "focused"])("leaves the list alone when a task ends while a row is %s", async (how) => {
    document.body.append(root);
    const running: OverlayInput[] = [{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "One", at: 0 }, { type: "ui/open" }, { type: "ui/toggleDrawer", drawer: "history" }];
    show(state(running));
    await settle();
    const row = rows()[0];
    if (how === "opened") head(0).click();
    else head(0).focus();
    show(state([...running, { type: "done", task: "t1", summary: "Done.", steps: 1 }]));
    await settle();
    expect(rows()[0]).toBe(row);
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("names a mode it does not know as it was written", async () => {
    read.mockResolvedValueOnce([entry({ mode: "watch" })]);
    show(state(open));
    await settle();
    expect(root.querySelector(".past-meta")?.textContent).toBe("watch · 9 steps · 1m 12s");
  });

  it("shows a request as text, never as markup", async () => {
    read.mockResolvedValueOnce([entry({ request: "<b>x</b>" })]);
    show(state(open));
    await settle();
    expect(root.querySelector(".past-request b")).toBeNull();
  });

  it("cannot be opened over a question, nor can Voice", () => {
    show(state([...started, { type: "ui/open" }, { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" }]));
    expect([button("History").disabled, button("Voice").disabled]).toEqual([true, true]);
  });
});

describe("the speaker button", () => {
  const voiceOn: OverlayInput = { type: "live_voice", voice_provider: "gemini", on: true, connected: true, spent_usd: 0, reason: "" };
  const button = (): HTMLButtonElement => root.querySelector<HTMLButtonElement>("[data-part=voice-sound]")!;

  it("is there only while Cloud voice is on", () => {
    show(state([{ type: "ui/open" }]));
    expect(button().hidden).toBe(true);
    show(state([{ type: "ui/open" }, voiceOn]));
    expect(button().hidden).toBe(false);
    show(state([{ type: "ui/open" }, { type: "ui/openingVoice", provider: "gemini" }]));
    expect(button().hidden).toBe(false);
  });

  it("says what a click does, and that replies are muted", () => {
    const on = state([{ type: "ui/open" }, voiceOn, { type: "voice_listening" }]);
    show(on);
    expect(button().getAttribute("aria-label")).toBe("Mute spoken replies");
    expect(button().dataset["muted"]).toBe("false");
    expect(root.querySelector<HTMLInputElement>("[data-part=input]")!.placeholder).toContain("Speak over a reply");
    button().click();
    expect(intents.at(-1)).toEqual({ type: "toggleVoiceSound" });
    show(reduce(on, { type: "ui/toggleVoiceSound" }));
    expect(button().getAttribute("aria-label")).toBe("Turn spoken replies on");
    expect(button().dataset["muted"]).toBe("true");
    expect(root.querySelector<HTMLInputElement>("[data-part=input]")!.placeholder).toBe("Speak or type. Replies are muted.");
  });
});
