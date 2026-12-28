import { expect, it } from "vitest";
import { initialState, reduce, type OverlayInput, type Preferences } from "../src/core/overlayState";
import type { AgentCommand, AgentEvent } from "../src/core/protocol";
import { routeRemote } from "../src/core/remoteRouter";
import { routeShortcut } from "../src/core/shortcutRouter";
import { NO_KEY_LABELS } from "../src/core/shortcuts";
import { Controller } from "../src/ui/controller";
import { forwardedState } from "../src/ui/shellSync";
import { createView } from "../src/ui/view";
import { VoiceLink } from "../src/ui/voice";

/** The bar as `main.ts` wires it, with a fake agent and fake speech. */
function bar(preferences: Preferences = {}) {
  const root = document.createElement("div");
  document.body.replaceChildren(root);
  const sent: AgentCommand[] = [];
  let agent: (event: AgentEvent) => void = () => {};
  let hears: ((text: string, final: boolean) => void) | null = null;
  let tasks = 0;
  let stopped: string | null = null;
  const show = createView(root, (intent) => controller.handle(intent), () => NO_KEY_LABELS, { available: true, get stopped() { return stopped; } }, async () => []);
  const voice = new VoiceLink(
    { available: true, start: (onText) => { hears = onText; stopped = null; }, stop: () => { hears = null; } },
    { heard: (text) => controller.hear(text), submit: (text) => controller.handle({ type: "submit", text }) },
  );
  const controller: Controller = new Controller({
    transport: { send: (command) => { sent.push(command); }, onEvent: (handler) => { agent = handler; return () => {}; } },
    render: (state) => { voice.update(state); show(state); },
    clock: () => 0,
    newTaskId: () => `t${++tasks}`,
    openPane: () => {},
    preferences: { micOn: true, ...preferences },
  });
  const box = (): HTMLTextAreaElement => root.querySelector<HTMLTextAreaElement>("[data-part=input]")!;
  const press = (key: string): void => void box().dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
  const type = (text: string): void => {
    box().value = text;
    box().dispatchEvent(new Event("input", { bubbles: true }));
  };
  return {
    controller, sent, box, type,
    agent: (event: AgentEvent) => agent(event),
    say: (text: string) => hears?.(text, false),
    listening: () => hears !== null,
    note: () => root.querySelector("[data-part=voice-note]")?.textContent,
    toggle: () => controller.toggle(),
    fail: (why: string) => { stopped = why; },
    run: (text: string) => { type(text); press("Enter"); },
    click: (label: string) =>
      [...root.querySelectorAll("button")].find((b) => b.getAttribute("aria-label") === label || b.textContent?.startsWith(label))!.click(),
  };
}

const done = (task: string): AgentEvent => ({ type: "done", task, summary: "Saved", steps: 1 });
const running = (preferences?: Preferences) => {
  const it = bar(preferences);
  it.toggle();
  it.run("Export");
  return it;
};

it("keeps a half-typed follow-up through a retry on the pill", () => {
  const { agent, box, click, listening, say, toggle, type } = running();
  agent({ type: "failed", task: "t1", reason: "No", detail: "" });
  toggle();
  type("use the red one");
  click("Retry");
  agent(done("t2"));
  toggle();
  say("so anyway");
  expect([box().value, listening()]).toEqual(["use the red one", false]);
});

it("keeps a half-typed task while another agent's task runs", () => {
  const { agent, box, controller, listening, toggle, type } = bar();
  toggle();
  type("my long draft");
  for (const intent of routeRemote({ type: "run_task", text: "remote", mode: "act" }, controller.current)) controller.handle(intent);
  agent(done("t1"));
  toggle();
  expect([box().value, listening()]).toEqual(["my long draft", false]);
});

it("empties the box of a request that ran on the pill, and listens", () => {
  const { agent, box, listening, toggle } = running();
  agent(done("t1"));
  toggle();
  expect([box().value, listening()]).toEqual(["", true]);
});

it("keeps a change given back on the pill, after the result was dismissed", () => {
  const { agent, box, click, listening, note, run, toggle, type } = running();
  toggle();
  run("as a PDF");
  agent({ type: "steer", task: "t1", state: "taken" });
  toggle();
  agent(done("t1"));
  click("Dismiss");
  toggle();
  expect([box().value, listening(), note()]).toEqual(["as a PDF", false, "Not listening while the box has text you typed."]);
  type("");
  expect(listening()).toBe(true);
});

it("gives back a change that was not taken, after words typed since, though the task is stopped on the pill", () => {
  const { agent, box, controller, listening, run, toggle, type } = running();
  toggle();
  run("as a PDF");
  type("in colour");
  toggle();
  agent({ type: "steer", task: "t1", state: "not_taken" });
  controller.handle({ type: "stop" });
  toggle();
  expect([box().value, listening()]).toEqual(["in colour as a PDF", false]);
});

it("starts dictation with the one click that turns the mic on under an answer", () => {
  const { agent, click, controller, listening, toggle } = bar({ micOn: false });
  toggle();
  controller.handle({ type: "submit", text: "Export" });
  toggle();
  agent(done("t1"));
  expect(listening()).toBe(false);
  click("Microphone");
  expect(listening()).toBe(true);
});

it("leaves the mic alone while a task runs, by key as by click", () => {
  const { controller, toggle } = running();
  toggle();
  expect(routeShortcut("mic", controller.current)).toBeNull();
  expect(routeShortcut("mic", initialState())).toEqual({ type: "toggleMic" });
});

const cloud = (on: boolean): AgentEvent => ({ type: "live_voice", on, connected: on, spent_usd: 0, reason: "" });

it("leaves the mic alone while Cloud voice has the microphone, so dictation does not start when that ends", () => {
  const { agent, controller, listening, toggle } = bar();
  toggle();
  agent(cloud(true));
  expect(routeShortcut("mic", controller.current)).toBeNull();
  agent(cloud(false));
  expect(listening()).toBe(false);
  expect(routeShortcut("mic", controller.current)).toEqual({ type: "toggleMic" });
});

it("drops words heard so far when the panel closes under an answer, and keeps typed ones", () => {
  const { agent, box, say, toggle, type } = running();
  agent(done("t1"));
  toggle();
  say("delete the");
  toggle();
  toggle();
  expect(box().value).toBe("");
  type("delete the");
  toggle();
  toggle();
  expect(box().value).toBe("delete the");
});

it("drops words heard so far also when the mic was turned off before the panel closed", () => {
  const { agent, box, click, controller, say, toggle } = running();
  agent(done("t1"));
  toggle();
  say("delete the");
  click("Microphone");
  toggle();
  expect(controller.current).toMatchObject({ view: "pill", focused: false, invited: false });
  toggle();
  expect(box().value).toBe("");
});

it("keeps a task Cloud voice left in the box when the panel closes under an answer", () => {
  const { agent, box, toggle } = running();
  agent(done("t1"));
  toggle();
  agent(cloud(true));
  agent({ type: "voice_request", text: "open\nnotes", heard: "open notes", submit: false });
  expect(box().value).toBe("open\nnotes");
  toggle();
  toggle();
  expect(box().value).toBe("open\nnotes");
});

it("puts a request Cloud voice drafted in the box, and only the person's own Enter runs it", () => {
  const { agent, box, sent, toggle, type } = bar();
  toggle();
  agent(cloud(true));
  agent({ type: "voice_request", text: "เปิดเครื่องคิดเลข", heard: "", submit: false });
  expect([box().value, sent.length]).toEqual(["เปิดเครื่องคิดเลข", 0]);
  type("เปิดเครื่องคิดเลข แบบวิทยาศาสตร์");
  agent({ type: "voice_request", text: "Open Mail", heard: "", submit: false });
  expect([box().value, sent.length]).toEqual(["เปิดเครื่องคิดเลข แบบวิทยาศาสตร์", 0]);
  box().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  expect(sent).toEqual([expect.objectContaining({ type: "start", text: "เปิดเครื่องคิดเลข แบบวิทยาศาสตร์" })]);
});

it("keeps a change being typed to a finished task when Cloud voice drafts another request", () => {
  const { agent, box, sent, toggle, type } = running();
  agent(done("t1"));
  toggle();
  agent(cloud(true));
  type("now in colour");
  agent({ type: "voice_request", text: "Open Calculator", heard: "", submit: false });
  expect([box().value, sent.length]).toEqual(["now in colour", 1]);
});

it("says how to talk after a task, though dictation stopped on its own before it", () => {
  const { agent, click, fail, listening, note, run, toggle } = bar();
  toggle();
  fail("No microphone was found.");
  run("Export");
  toggle();
  agent(done("t1"));
  expect(note()).toBe("Not listening. Click the mic to talk.");
  click("Microphone");
  expect([listening(), note()]).toEqual([true, "Listening for a follow-up with dictation."]);
});

it("empties the box of a change given back in two lines once it is sent", () => {
  const { agent, box, controller, sent, toggle } = running();
  toggle();
  controller.handle({ type: "submit", text: "in\r\n red" });
  agent({ type: "steer", task: "t1", state: "not_taken" });
  expect(box().value).toBe("in\n red");
  box().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  expect([box().value, sent.at(-1)]).toEqual(["", expect.objectContaining({ text: "in\n red" })]);
});

it("listens while the box has only spaces", () => {
  const { listening, toggle, type } = bar();
  toggle();
  type(" ");
  expect(listening()).toBe(true);
});

it("keeps the words in the box from the other windows", () => {
  const { controller, toggle, type } = bar();
  toggle();
  type("my password is");
  expect(JSON.stringify(forwardedState(controller.current))).not.toContain("my password is");
});

it("keeps the words being said from the other windows", () => {
  const said: OverlayInput[] = [
    { type: "ui/open" }, { type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" },
    { type: "voice_activity", state: "hearing", text: "my password is", resumes: false }];
  const forwarded = forwardedState(said.reduce(reduce, initialState()));
  expect(JSON.stringify(forwarded)).not.toContain("my password is");
  expect(forwarded.liveVoice.on).toBe(true);
});

it("keeps a past request put back in the box through a closed bar, and does not dictate over it", () => {
  const { box, click, controller, listening, toggle } = bar();
  toggle();
  controller.handle({ type: "reuse", text: "Rename\r\nthe files" });
  toggle();
  toggle();
  click("Microphone");
  expect([box().value, controller.current.micOn, listening()]).toEqual(["Rename\nthe files", true, false]);
});
