import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { isNative } from "../src/core/native";
import { reduce, initialState, type OverlayInput, type OverlayState } from "../src/core/overlayState";
import type { AgentCommand, AgentEvent } from "../src/core/protocol";
import { REQUEST_LIMIT, tooLong } from "../src/core/requestLimit";
import { NO_KEY_LABELS } from "../src/core/shortcuts";
import { Controller } from "../src/ui/controller";
import { createView } from "../src/ui/view";

const after = (inputs: OverlayInput[], limit: number | null = REQUEST_LIMIT): OverlayState =>
  inputs.reduce(reduce, initialState({ requestLimit: limit }));
const open: OverlayInput = { type: "ui/open" };

describe("a request too long to send", () => {
  it("has the limit the core has", () => {
    const limits = readFileSync("src-tauri/src/native_agent/planner/limits.rs", "utf8");
    expect(limits).toContain("REQUEST_BYTES: usize = 16 * 1024;");
    expect(REQUEST_LIMIT).toBe(16 * 1024);
  });

  it("is measured in UTF-8, without the space around it", () => {
    const prompt = after([open]);
    expect(tooLong(prompt, ` ${"a".repeat(REQUEST_LIMIT)}\n`)).toBe("");
    expect(tooLong(prompt, "a".repeat(REQUEST_LIMIT + 1))).toBe("Too long to send. Take out at least one character.");
    const fits = Math.floor(REQUEST_LIMIT / 3);
    expect(tooLong(prompt, "ก".repeat(fits))).toBe("");
    expect(tooLong(prompt, "ก".repeat(fits + 1200))).toBe("Too long to send. Take out at least 1,200 characters.");
    expect(tooLong(prompt, "🦉".repeat(REQUEST_LIMIT / 4 + 2))).toBe("Too long to send. Take out at least 2 characters.");
  });

  it("has no limit with the Python bridge", () => {
    expect(tooLong(after([open], null), "a".repeat(REQUEST_LIMIT * 2))).toBe("");
  });

  it("counts a change together with the task and the changes the agent took", () => {
    const started = after([open, { type: "ui/submit", task: "t1", text: "a".repeat(REQUEST_LIMIT - 100), at: 0 }]);
    const room = 100 - "\n\nChanged while it ran: ".length;
    expect(tooLong(started, "b".repeat(room))).toBe("");
    expect(tooLong(started, "b".repeat(room + 3))).toBe("Too long to send together with the task. Take out at least 3 characters.");
    const taken = [{ type: "ui/steer", text: "bb" }, { type: "steer", task: "t1", state: "taken" }] satisfies OverlayInput[];
    const changed = taken.reduce<OverlayState>(reduce, started);
    const left = room - "\n\nChanged while it ran: bb".length;
    expect(tooLong(changed, "c".repeat(left))).toBe("");
    expect(tooLong(changed, "c".repeat(left + 1))).toContain("one character");
  });

  it("keeps the limit for the next task", () => {
    expect(after([open, { type: "ui/close" }, open]).requestLimit).toBe(REQUEST_LIMIT);
  });
});

function bar(requestLimit: number | null) {
  const root = document.createElement("div");
  document.body.replaceChildren(root);
  const sent: AgentCommand[] = [];
  let agent: (event: AgentEvent) => void = () => {};
  const show = createView(root, (intent) => controller.handle(intent), () => NO_KEY_LABELS, false, async () => []);
  const controller: Controller = new Controller({
    transport: { send: (command) => void sent.push(command), onEvent: (handler) => { agent = handler; return () => {}; } },
    render: show,
    clock: () => 0,
    newTaskId: () => "t1",
    openPane: () => {},
    preferences: { requestLimit },
  });
  controller.toggle();
  const box = root.querySelector<HTMLTextAreaElement>("[data-part=input]")!;
  const note = root.querySelector<HTMLElement>("[data-part=request-note]")!;
  const type = (text: string): void => {
    box.value = text;
    box.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const enter = (): void => void box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  return { agent: (event: AgentEvent) => agent(event), box, controller, enter, note, sent, type };
}

const starts = (sent: AgentCommand[]): AgentCommand[] => sent.filter(({ type }) => type === "start" || type === "follow_up");

it("says so in the panel before anything is sent, and keeps the words", () => {
  const { box, enter, note, sent, type } = bar(REQUEST_LIMIT);
  expect(note.hidden).toBe(true);
  const long = "a".repeat(REQUEST_LIMIT + 2);
  type(long);
  expect(note.hidden).toBe(false);
  expect(note.textContent).toBe("Too long to send. Take out at least 2 characters.");
  enter();
  expect(starts(sent)).toEqual([]);
  expect(box.value).toBe(long);
  type(long.slice(2));
  expect(note.hidden).toBe(true);
  enter();
  expect(starts(sent)).toHaveLength(1);
});

it("puts spoken words that are too long in the box", () => {
  const { box, controller, note, sent } = bar(REQUEST_LIMIT);
  const long = "a".repeat(REQUEST_LIMIT + 1);
  controller.handle({ type: "submit", text: long });
  expect(starts(sent)).toEqual([]);
  expect(box.value).toBe(long);
  expect(note.textContent).toContain("one character");
});

it("sends any length to the Python bridge", () => {
  const { enter, note, sent, type } = bar(null);
  type("a".repeat(REQUEST_LIMIT + 1));
  expect(note.hidden).toBe(true);
  enter();
  expect(starts(sent)).toHaveLength(1);
});

it("is native only where the core marks the page", () => {
  expect(isNative(new URLSearchParams("view=bar&native=1"))).toBe(true);
  for (const url of ["view=bar", "view=bar&native=0", "view=bar&portable=1"]) expect(isNative(new URLSearchParams(url))).toBe(false);
});
