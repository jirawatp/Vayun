import { describe, expect, it } from "vitest";
import { initialState, reduce, type OverlayInput, type OverlayState } from "../src/core/overlayState";
import { windowEffects } from "../src/core/windowEffects";

const after = (from: OverlayState, inputs: OverlayInput[]): OverlayState => inputs.reduce(reduce, from);
const idle = initialState();
const prompt = after(idle, [{ type: "ui/open" }]);
const thinking = after(prompt, [{ type: "ui/submit", task: "t1", text: "Export this report", at: 0 }]);
const working = after(thinking, [{ type: "step", task: "t1", n: 1, title: "Clicking Export", dry: false }]);
const done = after(working, [{ type: "done", task: "t1", summary: "Saved it", steps: 3 }]);
/** A task shown in the panel, as chosen in Settings, while the keyboard stays with the app you were in. */
const panelWorking = after(initialState({ defaultView: "panel" }), [
  { type: "ui/open" },
  { type: "ui/submit", task: "t1", text: "Export this report", at: 0 },
  { type: "step", task: "t1", n: 1, title: "Clicking Export", dry: false },
]);
const types = (prev: OverlayState, next: OverlayState): string[] => windowEffects(prev, next).map((e) => e.type);

describe("windowEffects", () => {
  it("shows the bar and takes the keyboard when the prompt opens", () => {
    expect(types(idle, prompt)).toEqual(["show", "takeFocus"]);
  });

  it("hands the keyboard back to the app you were in once a task starts", () => {
    expect(types(prompt, thinking)).toContain("returnFocus");
  });

  it("keeps a record of a withdrawn task that had already done something", () => {
    const effects = windowEffects(working, after(working, [{ type: "stopped", task: "t1", withdrawn: true }]));
    expect(effects).toContainEqual({ type: "record", entry: expect.objectContaining({ outcome: "stopped", steps: 1 }) });
  });

  it("keeps no record of a task that was withdrawn before it did anything, and takes no keyboard", () => {
    const withdrawn = after(thinking, [{ type: "stopped", task: "t1", withdrawn: true }]);
    expect(windowEffects(thinking, withdrawn)).toEqual([{ type: "escape", on: false }]);
  });

  it("starts listening for Esc twice once a task runs", () => {
    expect(windowEffects(prompt, thinking)).toContainEqual({ type: "escape", on: true });
  });

  it("stops listening for Esc when the task ends", () => {
    expect(windowEffects(working, done)).toContainEqual({ type: "escape", on: false });
  });

  it("does nothing between two running phases", () => {
    expect(windowEffects(thinking, working)).toEqual([]);
  });

  it("hides the bar and gives the keyboard back when the prompt closes", () => {
    expect(types(prompt, idle)).toEqual(["hide", "returnFocus"]);
  });

  it("gives the keyboard back after a question is answered in the bar", () => {
    const asked = after(working, [{ type: "confirm", task: "t1", id: "c", question: "Send?", allow: "Send" }]);
    const answered = after(asked, [{ type: "ui/answer", allow: true }]);
    expect(types(asked, answered)).toContain("returnFocus");
  });

  it("gives the keyboard back when the agent resumes", () => {
    const paused = after(working, [{ type: "paused", task: "t1", reason: "r", resumable: true }]);
    const resumed = after(paused, [{ type: "resumed", task: "t1" }]);
    expect(types(paused, resumed)).toContain("returnFocus");
  });

  it("gives the keyboard back when a task is stopped from the bar", () => {
    expect(types(working, after(working, [{ type: "ui/stop" }]))).toContain("returnFocus");
  });

  it("keeps a stopped task's notice on screen, then hides it once it settles", () => {
    const stopped = after(working, [{ type: "ui/stop" }]);
    expect(types(working, stopped)).not.toContain("hide");
    expect(types(stopped, after(stopped, [{ type: "ui/settle" }]))).toEqual(["hide", "returnFocus"]);
  });

  it("never forwards a private request to History after sharing was turned off", () => {
    const privateRun = after(idle, [
      { type: "ui/setPreferences", chosen: { defaultView: idle.defaultView, sharing: { kind: "app", app: "Notes" } } },
      { type: "ui/open" },
      { type: "ui/submit", task: "t1", text: "private", at: 0 },
      { type: "ui/setPreferences", chosen: { defaultView: idle.defaultView, sharing: { kind: "all" } } },
    ]);
    expect(privateRun.shared).toEqual("Notes");
    expect(privateRun.sharing.kind).toEqual("all");
    for (const end of [
      after(privateRun, [{ type: "done", task: "t1", summary: "Saved", steps: 3 }]),
      after(privateRun, [{ type: "ui/stop" }]),
      after(privateRun, [{ type: "failed", task: "t1", reason: "Unavailable", detail: "" }]),
    ]) {
      expect(types(privateRun, end)).not.toContain("record");
    }
  });

  it("records a finished task with what was asked and how it ended", () => {
    expect(windowEffects(working, done)).toContainEqual({
      type: "record",
      entry: { task: "t1", request: "Export this report", mode: "act", outcome: "done", summary: "Saved it", steps: 1, durationMs: 0 },
    });
  });

  it("records a failure", () => {
    const failed = after(working, [{ type: "failed", task: "t1", reason: "Couldn't find it", detail: "" }]);
    expect(windowEffects(working, failed)).toContainEqual({
      type: "record",
      entry: { task: "t1", request: "Export this report", mode: "act", outcome: "failed", summary: "Couldn't find it", steps: 1, durationMs: 0 },
    });
  });

  it("records the request with the changes the agent read while it ran", () => {
    const changed = after(working, [
      { type: "ui/steer", text: "PDF, not Word" },
      { type: "steer", task: "t1", state: "taken" },
      { type: "steer", task: "t1", state: "read" },
    ]);
    const ended = after(changed, [{ type: "done", task: "t1", summary: "Saved it", steps: 3 }]);
    expect(windowEffects(changed, ended)).toContainEqual({
      type: "record",
      entry: {
        task: "t1",
        request: "Export this report\n\nChanged while it ran: PDF, not Word",
        mode: "act", outcome: "done", summary: "Saved it", steps: 1, durationMs: 0,
      },
    });
  });

  it("records a task that was stopped", () => {
    const stopped = after(working, [{ type: "ui/stop" }]);
    expect(windowEffects(working, stopped)).toContainEqual({
      type: "record",
      entry: { task: "t1", request: "Export this report", mode: "act", outcome: "stopped", summary: "", steps: 1, durationMs: 0 },
    });
  });

  it("records how long the task took", () => {
    const timed = after(working, [{ type: "ui/tick", at: 12_000 }]);
    const finished = after(timed, [{ type: "done", task: "t1", summary: "Saved it", steps: 3 }]);
    expect(windowEffects(timed, finished)).toContainEqual({
      type: "record",
      entry: { task: "t1", request: "Export this report", mode: "act", outcome: "done", summary: "Saved it", steps: 1, durationMs: 12_000 },
    });
    // Stopping forgets the elapsed time, so the record must come from the running state.
    expect(windowEffects(timed, after(timed, [{ type: "ui/stop" }]))).toContainEqual({
      type: "record",
      entry: { task: "t1", request: "Export this report", mode: "act", outcome: "stopped", summary: "", steps: 1, durationMs: 12_000 },
    });
  });

  it("records nothing when a finished task is dismissed", () => {
    const dismissed = after(done, [{ type: "ui/dismiss" }]);
    expect(types(done, dismissed)).toEqual(["hide", "returnFocus"]);
  });

  it("shows the bar without taking the keyboard when a task starts from elsewhere", () => {
    const external = after(idle, [{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "x", at: 0 }]);
    expect(types(idle, external)).toEqual(["show", "escape"]);
  });

  it("does nothing when nothing changed", () => {
    expect(windowEffects(working, working)).toEqual([]);
  });

  describe("the panel", () => {
    it("takes the keyboard when opened over a running task", () => {
      expect(types(working, reduce(working, { type: "ui/open" }))).toEqual(["takeFocus"]);
    });

    it("gives the keyboard back when it collapses to the pill", () => {
      const panel = reduce(working, { type: "ui/open" });
      expect(types(panel, reduce(panel, { type: "ui/close" }))).toEqual(["returnFocus"]);
    });

    it("gives the keyboard back once a follow-up is sent", () => {
      const open = reduce(done, { type: "ui/open" });
      const sent = reduce(open, { type: "ui/submit", task: "t2", text: "Now email it", at: 1 });
      expect(types(open, sent).filter((t) => t === "returnFocus")).toEqual(["returnFocus"]);
    });

    it("is never taken by the agent's own progress", () => {
      const next = reduce(panelWorking, { type: "step", task: "t1", n: 2, title: "Typing", dry: false });
      expect(types(panelWorking, next)).toEqual([]);
    });
  });
});
