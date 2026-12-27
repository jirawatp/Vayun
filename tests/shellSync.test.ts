import { describe, expect, it } from "vitest";
import { initialState, reduce, type OverlayInput, type OverlayState } from "../src/core/overlayState";
import { createShellSync } from "../src/ui/shellSync";

const after = (from: OverlayState, inputs: OverlayInput[]): OverlayState => inputs.reduce(reduce, from);

function recorder() {
  const calls: [string, unknown][] = [];
  return { calls, invoke: (command: string, args?: Record<string, unknown>) => (calls.push([command, args]), Promise.resolve(null)) };
}

describe("createShellSync", () => {
  it("shows the bar and takes the keyboard when the prompt opens", () => {
    const shell = recorder();
    const sync = createShellSync(shell);
    const idle = initialState();
    sync(idle);
    sync(after(idle, [{ type: "ui/open" }]));
    const names = shell.calls.map(([name]) => name);
    expect(names).toContain("show_bar");
    expect(names).toContain("take_focus");
  });

  it("passes only what the ink and mascot draw, once per visual change", () => {
    const shell = recorder();
    const sync = createShellSync(shell);
    sync(initialState());
    const working = after(initialState(), [
      { type: "ui/open" },
      { type: "ui/submit", task: "t1", text: "A private request", at: 0, fromAgent: true },
      { type: "step", task: "t1", n: 1, title: "A past step", dry: false },
      { type: "step", task: "t1", n: 2, title: "Looking at Notes", dry: false },
    ]);
    sync(working);
    sync(reduce(working, { type: "ui/tick", at: 1000 }));
    sync(reduce(working, { type: "step", task: "t1", n: 3, title: "Clicking", dry: false }));
    const calls = shell.calls.filter(([name]) => name === "forward_state").map(([, args]) => args);
    expect(calls).toHaveLength(3);
    expect(calls[0]).toMatchObject({ state: { phase: "idle" } });
    expect(calls[1]).toMatchObject({ state: { phase: "working", fromAgent: true, step: { title: "Looking at Notes" } } });
    expect(calls[2]).toMatchObject({ state: { step: { title: "Clicking" } } });
    expect(JSON.stringify(calls)).not.toMatch(/steps|A private request|A past step/);
  });

  it("refreshes the guide and hides the question when a pause leaves it pending in the bar", () => {
    const shell = recorder();
    const sync = createShellSync(shell);
    const asking = after(initialState(), [
      { type: "ui/open" },
      { type: "ui/submit", task: "t1", text: "Start", at: 0 },
      { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" },
    ]);
    sync(asking);
    sync(reduce(asking, { type: "paused", task: "t1", reason: "Paused", resumable: true }));
    const guide = { n: 1, total: 1, shape: "circle", label: "Here", title: "Click", x: 3, y: 1, w: 40, h: 40 };
    sync({ ...asking, phase: "guiding", guide });
    sync({ ...asking, phase: "guiding", guide: { ...guide, x: 4 } });
    const calls = shell.calls.filter(([name]) => name === "forward_state").map(([, args]) => args);
    expect(calls).toHaveLength(4);
    expect(calls[1]).toMatchObject({ state: { phase: "paused", confirm: null } });
    expect(calls[3]).toMatchObject({ state: { guide: { x: 4 } } });
  });

  it("asks for the edge ring when a task starts, and only when the marks change", () => {
    const shell = recorder();
    const sync = createShellSync(shell);
    const idle = initialState();
    const open = after(idle, [{ type: "ui/open" }]);
    const running = after(open, [{ type: "ui/submit", task: "t1", text: "Export", at: 0 }]);
    sync(idle);
    sync(open);
    sync(running);
    sync(reduce(running, { type: "step", task: "t1", n: 1, title: "Clicking", dry: false }));
    const marks = shell.calls.filter(([name]) => name === "set_marks").map(([, args]) => args);
    expect(marks).toEqual([{ marks: { ring: "none", ink: false } }, { marks: { ring: "blue", ink: false } }]);
  });

  it("records a finished task", () => {
    const shell = recorder();
    const sync = createShellSync(shell);
    const running = after(initialState(), [
      { type: "ui/open" },
      { type: "ui/submit", task: "t1", text: "Export", at: 0 },
      { type: "ui/tick", at: 5_000 },
    ]);
    sync(running);
    sync(reduce(running, { type: "done", task: "t1", summary: "ok", steps: 0 }));
    expect(shell.calls).toContainEqual([
      "record_history",
      { entry: { task: "t1", request: "Export", mode: "act", outcome: "done", summary: "ok", steps: 0, durationMs: 5_000 } },
    ]);
  });

  it("turns Esc listening on with the task", () => {
    const shell = recorder();
    const sync = createShellSync(shell);
    sync(after(initialState(), [{ type: "ui/open" }]));
    sync(after(initialState(), [{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "x", at: 0 }]));
    expect(shell.calls).toContainEqual(["set_escape", { on: true }]);
  });

  it("passes the other windows a question without its picture or the text read from the window", () => {
    const shell = recorder();
    const asked = after(initialState(), [
      { type: "ui/open" },
      { type: "ui/submit", task: "t1", text: "Click when it lights", at: 0 },
      {
        type: "confirm",
        task: "t1",
        id: "c2",
        question: "Click in the area?",
        allow: "Allow",
        preview: "data:image/png;base64,iVBORw0KGgo=",
        screen_text: ["Account 4711"],
        target: "the lit cell",
      },
    ]);
    createShellSync(shell)(asked);
    const [name, args] = shell.calls[0] as [string, { state: OverlayState }];
    expect(name).toBe("forward_state");
    expect(args.state.confirm).toMatchObject({ id: "c2", question: "Click in the area?", preview: null, screenText: [] });
    expect(JSON.stringify(args.state)).not.toContain("base64");
    expect(JSON.stringify(args.state)).not.toContain("Account 4711");
    expect(JSON.stringify(args.state)).not.toContain("the lit cell");
    // The bar's own state keeps them.
    expect(asked.confirm?.screenText).toEqual(["Account 4711"]);
  });
});
