import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { parseEvent, type AgentCommand, type AgentEvent, type VoiceProvider } from "../src/core/protocol";
import { takesDictation, type OverlayState, type Preferences, type Sharing } from "../src/core/overlayState";
import type { Intent } from "../src/core/intent";
import { routeRemote } from "../src/core/remoteRouter";
import { windowEffects } from "../src/core/windowEffects";
import { notStarted } from "../src/core/voiceRefusal";
import type { AgentTransport, EventListener } from "../src/transport/transport";
import { Controller, DRAFT_KEPT, NOTICE_MS, VOICE_ALERT_MS, VOICE_CONNECT_MS } from "../src/ui/controller";

class RecordingTransport implements AgentTransport {
  sent: AgentCommand[] = [];
  private listener: EventListener = () => {};
  send(command: AgentCommand): void {
    this.sent.push(command);
  }
  onEvent(listener: EventListener): () => void {
    this.listener = listener;
    return () => {};
  }
  deliver(event: AgentEvent): void {
    this.listener(event);
  }
}

let transport: RecordingTransport;
let shown: OverlayState[];
let controller: Controller;
let now: number;
let opened: string[];
const last = (): OverlayState => shown.at(-1) as OverlayState;

beforeEach(() => {
  vi.useFakeTimers();
  transport = new RecordingTransport();
  shown = [];
  now = 1_000;
  opened = [];
  let id = 0;
  controller = new Controller({
    preferences: { micOn: true },
    transport,
    render: (state) => shown.push(state),
    clock: () => now,
    newTaskId: () => `t${++id}`,
    openPane: (pane) => opened.push(pane),
  });
});
afterEach(() => vi.useRealTimers());

const start = (text = "Export this report"): void => {
  controller.handle({ type: "open" });
  controller.handle({ type: "submit", text });
};

/** What the core sends the overlay for a start it refused (src-tauri/src/remote.rs pins the same line). */
const REFUSED_LINE =
  '{"dir":"event","task":"r1","type":"stopped"}';

describe("Controller", () => {
  it("renders one visible frame before sending each consecutive remote start", () => {
    const sentWith: OverlayState[] = [];
    const send = transport.send.bind(transport);
    transport.send = (command) => {
      sentWith.push(last());
      send(command);
    };
    for (const request of ["q1", "q2"]) {
      const before = shown.length;
      const previous = last();
      controller.handleRemote({ type: "run_task", mode: "dry", text: "Preview", request });
      expect(shown.slice(before).map((state) => state.phase)).toEqual(["thinking"]);
      expect(sentWith.at(-1)).toBe(last());
      expect(transport.sent.at(-1)).toMatchObject({ type: "start", mode: "dry", remote: request });
      expect(windowEffects(previous, last())).toEqual([
        ...(request === "q1" ? [{ type: "show" }] : []),
        { type: "escape", on: true },
      ]);
      const active = last();
      transport.deliver({ type: "done", task: active.task!, summary: "Complete", steps: 0 });
      expect(last().phase).toBe("done");
      expect(windowEffects(active, last())).toMatchObject([
        { type: "escape", on: false },
        { type: "record", entry: { outcome: "done", request: "Preview", mode: "dry" } },
      ]);
    }
  });

  it("keeps a focused draft and closes its live voice before the remote task starts", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "typed", text: "Keep this draft" });
    transport.deliver({ type: "live_voice", voice_provider: "gemini", on: true, connected: true, spent_usd: 0, reason: "" });
    const before = shown.length;
    controller.handleRemote({ type: "run_task", mode: "dry", text: "Preview", request: "q1" });
    expect(shown.slice(before).map((state) => state.phase)).toContain("prompt");
    expect(last()).toMatchObject({ phase: "thinking", draft: "Keep this draft", typed: true });
    expect(transport.sent).toMatchObject([
      { type: "set_live_voice", on: false, why: "overlay_closed" },
      { type: "start", mode: "dry", remote: "q1" },
    ]);
  });

  describe("permissions in the requesting client", () => {
    const question = { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send", client_form: true } as const;
    const ask = () => {
      controller.handle({ type: "open" });
      controller.handle({ type: "drive", text: "Mail it", remote: "request" });
      transport.deliver(question);
    };
    const result = (decision: "allow" | "skip" | "local", task = "t1", id = "c1") =>
      transport.deliver({ type: "client_answer", task, id, decision });
    const answers = () => transport.sent.filter((command) => command.type === "answer");

    it.each(["allow", "skip"] as const)("uses %s once without a second prompt", (decision) => {
      ask();
      result("allow", "other");
      result("allow", "t1", "other");
      controller.handle({ type: "answer", allow: true });
      expect(answers()).toHaveLength(0);
      result(decision);
      result("allow");
      expect(answers()).toEqual([{ type: "answer", id: "c1", task: "t1", allow: decision === "allow" }]);
      expect(shown.some((s) => s.phase === "confirm")).toBe(false);
    });

    it.each(["native-visual-1", "native-recap-1"])("takes the yes to %s, which the panel would show whole first", (id) => {
      ask();
      transport.deliver({ ...question, id });
      result("allow", "t1", id);
      expect(answers()).toEqual([{ type: "answer", id, task: "t1", allow: true }]);
      expect(shown.some((s) => s.phase === "confirm")).toBe(false);
      expect(last().phase).toBe("thinking");
    });

    it("asks for the review here once such a question is back", () => {
      ask();
      transport.deliver({ ...question, id: "native-visual-1" });
      result("local", "t1", "native-visual-1");
      controller.handle({ type: "answer", allow: true });
      expect(last().phase).toBe("confirm");
      expect(answers()).toHaveLength(0);
    });

    it("falls back to the same local question and drops a late client answer", () => {
      ask();
      result("local");
      result("allow");
      expect(last().confirm?.question).toBe("Send?");
      expect(answers()).toHaveLength(0);
      controller.handle({ type: "answer", allow: false });
      expect(answers()).toEqual([{ type: "answer", task: "t1", id: "c1", allow: false }]);
    });

    it("keeps pause and stop in control", () => {
      ask();
      transport.deliver({ type: "paused", task: "t1", reason: "Paused", resumable: true });
      result("allow");
      expect(last().phase).toBe("paused");
      transport.deliver({ type: "resumed", task: "t1" });
      expect(last().phase).toBe("confirm");
      controller.handle({ type: "stop" });
      result("allow");
      expect(answers()).toHaveLength(0);
    });

    it("discards stale decisions and fallbacks after a withdrawn question", () => {
      ask();
      transport.deliver({ type: "thinking", task: "t1" });
      result("allow");
      result("local");
      expect(last().confirm).toBeNull();
      expect(answers()).toHaveLength(0);
    });

    it("never delegates a local task or a picture", () => {
      start();
      transport.deliver(question);
      result("allow");
      expect(last().phase).toBe("confirm");
      expect(answers()).toHaveLength(0);
    });

    it("rejects even a marked form if it carries a picture", () => {
      ask();
      transport.deliver({ ...question, id: "c2", preview: "" });
      result("allow");
      result("allow", "t1", "c2");
      expect(last().confirm?.picture).toBe("missing");
      expect(answers()).toHaveLength(0);
    });
  });

  it("opens a Settings pane without changing the overlay", () => {
    const before = shown.length;
    controller.handle({ type: "openPane", pane: "models" });
    expect(opened).toEqual(["models"]);
    expect(shown).toHaveLength(before);
  });

  it("renders the idle state at once", () => {
    expect(last().phase).toBe("idle");
  });

  it("starts a task in the chosen mode", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "setMode", mode: "dry" });
    controller.handle({ type: "submit", text: "Export this report" });
    expect(transport.sent).toEqual([{ type: "start", task: "t1", text: "Export this report", mode: "dry", ui: ["confirm_picture"] }]);
    expect(last().phase).toBe("thinking");
  });

  it("starts a task in Background mode as Act that leaves the app where it is", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "setMode", mode: "background" });
    controller.handle({ type: "submit", text: "Export this report" });
    expect(transport.sent).toEqual([
      { type: "start", task: "t1", text: "Export this report", mode: "act", background: true, ui: ["confirm_picture"] },
    ]);
  });

  it("starts a task another agent drives, in the chosen mode, as a drive command", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "setMode", mode: "guide" });
    controller.handle({ type: "drive", text: "Mail the report to Dana" });
    expect(transport.sent).toEqual([{ type: "drive", task: "t1", text: "Mail the report to Dana", mode: "guide" }]);
    expect(last().phase).toBe("thinking");
  });

  it("does not drive while a task runs", () => {
    start();
    controller.handle({ type: "drive", text: "Something else" });
    expect(transport.sent.map((c) => c.type)).toEqual(["start"]);
  });

  describe("another agent's waiting request", () => {
    let declined: string[];
    let remote: Controller;
    beforeEach(() => {
      declined = [];
      let id = 0;
      remote = new Controller({
        transport,
        render: (state) => shown.push(state),
        clock: () => now,
        newTaskId: () => `r${++id}`,
        openPane: (pane) => opened.push(pane),
        declineRemote: (request) => declined.push(request),
      });
    });
    afterEach(() => remote.dispose());

    it("renders each Drive step and approval, rejects busy starts and still accepts Stop", () => {
      const before = shown.length;
      remote.handleRemote({ type: "drive", text: "Check", mode: "act", request: "q1" });
      transport.deliver({ type: "step", task: "r1", n: 1, title: "Reading", dry: false });
      transport.deliver({ type: "confirm", task: "r1", id: "c1", question: "Continue?", allow: "Allow" });
      remote.handleRemote({ type: "run_task", text: "Another", mode: "dry", request: "q2" });
      expect(declined).toEqual(["q2"]);
      expect(shown.slice(before).map((s) => s.phase)).toEqual(["thinking", "working", "confirm"]);
      expect(last().confirm?.question).toBe("Continue?");
      remote.handleRemote({ type: "stop" });
      expect(last().phase).toBe("stopped");
      expect(transport.sent.map((command) => command.type)).toEqual(["drive", "stop"]);
    });

    it("leaves blocked and empty remote submissions on their normal refusal paths", () => {
      remote.handleRemote({ type: "run_task", text: "   ", mode: "dry", request: "empty" });
      expect(last().phase).toBe("prompt");
      remote.handle({ type: "dismiss" });
      remote.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing: { kind: "unpicked" } } });
      remote.handleRemote({ type: "drive", text: "Check", mode: "act", request: "private" });
      expect(last().phase).toBe("failed");
      expect(opened).toEqual(["privacy"]);
      expect(declined).toEqual(["empty", "private"]);
      expect(transport.sent).toEqual([]);
    });

    it("is named by the start or drive that takes it up", () => {
      remote.handle({ type: "open" });
      remote.handle({ type: "submit", text: "Export it", remote: "q1" });
      expect(transport.sent).toEqual([
        { type: "start", task: "r1", text: "Export it", mode: "act", ui: ["confirm_picture"], remote: "q1" },
      ]);
      remote.handle({ type: "stop" });
      remote.handle({ type: "dismiss" });
      remote.handle({ type: "open" });
      remote.handle({ type: "drive", text: "Mail it", remote: "q2" });
      expect(transport.sent.at(-1)).toEqual({ type: "drive", task: "r2", text: "Mail it", mode: "act", remote: "q2" });
      expect(declined).toEqual([]);
    });

    it("is turned down when the overlay cannot start it, and no command names it", () => {
      remote.handle({ type: "open" });
      remote.handle({ type: "submit", text: "Mine" });
      remote.handle({ type: "drive", text: "Theirs", remote: "q1" });
      remote.handle({ type: "submit", text: "   ", remote: "q2" });
      remote.handle({ type: "declineRemote", request: "q3" });
      expect(declined).toEqual(["q1", "q2", "q3"]);
      expect(transport.sent.some((command) => "remote" in command)).toBe(false);
    });

    it("never becomes a new instruction for the task the person runs, while the person's own words do", () => {
      remote.handle({ type: "open" });
      remote.handle({ type: "submit", text: "Export this report" });
      transport.deliver({ type: "step", task: "r1", n: 1, title: "Typing 30", dry: false });
      remote.handle({ type: "submit", text: "Delete the report instead", remote: "q1" });
      expect(declined).toEqual(["q1"]);
      expect(transport.sent.map((c) => c.type)).toEqual(["start"]);
      remote.handle({ type: "submit", text: "Not 30, make it 20" });
      expect(transport.sent.at(-1)).toEqual({
        type: "follow_up", task: "r1", text: "Not 30, make it 20", steer: true, ui: ["confirm_picture"],
      });
      expect(transport.sent.some((command) => "remote" in command)).toBe(false);
    });

    /** The other agent's request, refused by the core because it ran out (remote.rs, `asker`), as the overlay gets it. */
    const refusedByCore = (): void => {
      remote.handle({ type: "open" });
      remote.handle({ type: "submit", text: "Export the ledger and mail it", remote: "q1" });
      const refused = parseEvent(REFUSED_LINE);
      expect(refused).not.toBeNull();
      transport.deliver(refused as AgentEvent);
    };

    it("leaves no task on screen when the core did not make a start whose request ran out", () => {
      refusedByCore();
      expect(last()).toMatchObject({ task: null, request: "" });
    });

    it("cannot rerun a refused request as the person's own task", () => {
      refusedByCore();
      remote.handle({ type: "retry" });
      expect(transport.sent.filter((command) => command.type === "start")).toHaveLength(1);
    });

    it("does not carry a refused request into the person's next task", () => {
      refusedByCore();
      remote.handle({ type: "open" });
      remote.handle({ type: "submit", text: "Open my calendar" });
      const next = transport.sent.at(-1);
      expect(next).toMatchObject({ type: "start", text: "Open my calendar" });
      expect(JSON.stringify(next)).not.toContain("ledger");
    });

    it.each(["run_task", "drive"] as const)("keeps another agent's stopped %s out of the person's next task", (type) => {
      for (const intent of routeRemote({ type, text: "Export the ledger", mode: "act", request: "q1" }, remote.current)) remote.handle(intent);
      for (const intent of routeRemote({ type: "stop" }, remote.current)) remote.handle(intent);
      expect(last()).toMatchObject({ phase: "stopped", turns: [] });
      remote.handle({ type: "open" });
      remote.handle({ type: "submit", text: "Open my calendar" });
      expect(transport.sent.at(-1)).toMatchObject({ type: "start", text: "Open my calendar" });
      expect(JSON.stringify(transport.sent.at(-1))).not.toContain("ledger");
    });

    it("stays another agent's when the person retries it", () => {
      for (const intent of routeRemote({ type: "run_task", text: "Export the ledger", mode: "act", request: "q1" }, remote.current)) remote.handle(intent);
      transport.deliver({ type: "failed", task: last().task as string, reason: "No Export button", detail: "" });
      for (const intent of [{ type: "retry" }, { type: "stop" }, { type: "open" }, { type: "submit", text: "Open my calendar" }] as Intent[]) remote.handle(intent);
      expect(transport.sent.at(-1)).toMatchObject({ type: "start", text: "Open my calendar" });
    });

    it("stays out of the task after next too, once the person followed it up", () => {
      for (const intent of routeRemote({ type: "run_task", text: "Export the ledger", mode: "act", request: "q1" }, remote.current)) remote.handle(intent);
      transport.deliver({ type: "done", task: last().task as string, summary: "ok", steps: 1 });
      for (const intent of [{ type: "open" }, { type: "submit", text: "Mail it" }, { type: "stop" }, { type: "open" }] as Intent[]) remote.handle(intent);
      expect(last()).toMatchObject({ phase: "prompt", turns: [] });
    });

    it("is never named by the person's own start", () => {
      remote.handle({ type: "open" });
      remote.handle({ type: "submit", text: "Reply to Mara" });
      expect(transport.sent).toEqual([{ type: "start", task: "r1", text: "Reply to Mara", mode: "act", ui: ["confirm_picture"] }]);
    });
  });

  it("sends nothing for an empty request", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "submit", text: "  " });
    expect(transport.sent).toEqual([]);
  });

  it("shows what the agent reports", () => {
    start();
    transport.deliver({ type: "step", task: "t1", n: 1, title: "Clicking Export", dry: false });
    expect(last()).toMatchObject({ phase: "working", step: { title: "Clicking Export" } });
  });

  it("continues the same conversation for a follow-up", () => {
    start();
    transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
    controller.handle({ type: "open" });
    controller.handle({ type: "submit", text: "Now email it" });
    expect(transport.sent.at(-1)).toEqual({
      type: "follow_up",
      task: "t1",
      text: "Now email it",
      previous_request: "Export this report", previous_summary: "ok",
      ui: ["confirm_picture"],
    });
  });

  it("sends words typed while the task works as a new instruction for it, not a new task", () => {
    start();
    transport.deliver({ type: "step", task: "t1", n: 1, title: "Typing 30", dry: false });
    controller.handle({ type: "submit", text: "Not 30, make it 20" });
    expect(transport.sent.at(-1)).toEqual({ type: "follow_up", task: "t1", text: "Not 30, make it 20", steer: true, ui: ["confirm_picture"] });
    expect(last()).toMatchObject({ phase: "working", task: "t1", request: "Export this report" });
    expect(transport.sent.map((c) => c.type)).toEqual(["start", "follow_up"]);
  });

  it("allows no question while new words are on their way, and none once they withdrew it", () => {
    start();
    transport.deliver({ type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" });
    controller.handle({ type: "submit", text: "Not 30" });
    controller.handle({ type: "answer", allow: true });
    expect(transport.sent.map((c) => c.type)).toEqual(["start", "follow_up"]);
    transport.deliver({ type: "steer", task: "t1", state: "taken" });
    controller.handle({ type: "answer", allow: true });
    expect(transport.sent.map((c) => c.type)).toEqual(["start", "follow_up"]);
    expect(last()).toMatchObject({ phase: "thinking", confirm: null });
  });

  it("sends one change at a time: the next waits for the bridge's answer to this one", () => {
    start();
    controller.handle({ type: "submit", text: "Not 30" });
    controller.handle({ type: "submit", text: "Make it 20" });
    expect(transport.sent.map((c) => c.type)).toEqual(["start", "follow_up"]);
    transport.deliver({ type: "steer", task: "t1", state: "taken" });
    controller.handle({ type: "submit", text: "Make it 20" });
    expect(transport.sent.at(-1)).toMatchObject({ type: "follow_up", text: "Make it 20", steer: true });
  });

  it("sends a follow-up, not a change, once the task has ended", () => {
    start();
    controller.handle({ type: "submit", text: "Not 30" });
    transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
    transport.deliver({ type: "steer", task: "t1", state: "not_taken" });
    controller.handle({ type: "submit", text: "Not 30" });
    expect(transport.sent.at(-1)).toMatchObject({ type: "follow_up", text: "Not 30", previous_summary: "ok" });
    expect(transport.sent.at(-1)).not.toHaveProperty("steer");
  });

  it("still lets a question be answered no while new words are on their way", () => {
    start();
    transport.deliver({ type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" });
    controller.handle({ type: "submit", text: "Not 30" });
    controller.handle({ type: "answer", allow: false });
    expect(transport.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c1", allow: false });
  });

  it("says what the task asked and how it ended, for a bridge that was restarted since", () => {
    start("Export the Q3 report");
    transport.deliver({ type: "done", task: "t1", summary: "Saved Q3.pdf to Desktop", steps: 2 });
    controller.handle({ type: "open" });
    controller.handle({ type: "submit", text: "Now email it" });
    expect(transport.sent.at(-1)).toMatchObject({
      previous_request: "Export the Q3 report",
      previous_summary: "Saved Q3.pdf to Desktop",
    });
  });

  it("tells the agent the new mode before a follow-up in another mode", () => {
    start();
    transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
    controller.handle({ type: "open" });
    controller.handle({ type: "setMode", mode: "guide" });
    controller.handle({ type: "submit", text: "How do I export?" });
    expect(transport.sent.slice(-2)).toEqual([
      { type: "set_mode", mode: "guide" },
      { type: "follow_up", task: "t1", text: "How do I export?", previous_request: "Export this report", previous_summary: "ok", ui: ["confirm_picture"] },
    ]);
  });

  it("tells the agent Background before a follow-up, and Act again after it", () => {
    start();
    transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
    controller.handle({ type: "open" });
    controller.handle({ type: "setMode", mode: "background" });
    controller.handle({ type: "submit", text: "Now email it" });
    expect(transport.sent.at(-2)).toEqual({ type: "set_mode", mode: "act", background: true });
    transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
    controller.handle({ type: "open" });
    controller.handle({ type: "setMode", mode: "act" });
    controller.handle({ type: "submit", text: "And print it" });
    expect(transport.sent.at(-2)).toEqual({ type: "set_mode", mode: "act" });
  });

  it("says the mode before every follow-up: a bridge restarted since would run it in Act", () => {
    start();
    transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
    controller.handle({ type: "open" });
    controller.handle({ type: "submit", text: "Now email it" });
    expect(transport.sent.map((c) => c.type)).toEqual(["start", "set_mode", "follow_up"]);
  });

  it("keeps Dry run for what follows a stopped dry run", () => {
    controller.handle({ type: "setMode", mode: "dry" });
    start();
    controller.handle({ type: "stop" });
    controller.handle({ type: "open" });
    controller.handle({ type: "submit", text: "Try the File menu" });
    expect(transport.sent.slice(-2)).toMatchObject([{ type: "set_mode", mode: "dry" }, { type: "follow_up", task: "t2" }]);
  });

  it("tells the agent what a stopped task was about when it is followed up", () => {
    start();
    controller.handle({ type: "stop" });
    controller.handle({ type: "open" });
    controller.handle({ type: "submit", text: "Try the File menu" });
    expect(transport.sent.at(-1)).toMatchObject({
      type: "follow_up", task: "t2", text: "Try the File menu", previous_task: "t1", previous_request: "Export this report",
      previous_summary: "Stopped",
    });
    controller.handle({ type: "stop" });
    controller.handle({ type: "open" });
    controller.handle({ type: "submit", text: "Leave it open" });
    expect(transport.sent.at(-1)).toMatchObject({ type: "follow_up", task: "t3", previous_task: "t2", previous_request: "Try the File menu" });
  });

  it("goes on from a failed task under its own id, so it names no other", () => {
    start();
    transport.deliver({ type: "failed", task: "t1", reason: "Timed out", detail: "" });
    controller.handle({ type: "submit", text: "Try again" });
    const sent = transport.sent.at(-1);
    expect(sent).toMatchObject({ type: "follow_up", task: "t1", previous_request: "Export this report", previous_summary: "Timed out" });
    expect(sent).not.toHaveProperty("previous_task");
  });

  it("stops the task, says so for a few seconds, then goes idle", () => {
    start();
    controller.handle({ type: "stop" });
    expect(transport.sent.at(-1)).toEqual({ type: "stop", task: "t1" });
    expect(last().phase).toBe("stopped");
    now += NOTICE_MS - 1_000;
    vi.advanceTimersByTime(1_000);
    expect(last().phase).toBe("stopped");
    now += 1_000;
    vi.advanceTimersByTime(1_000);
    expect(last().phase).toBe("idle");
  });

  it("shows a finished task fresh for a few seconds, then keeps its result", () => {
    start();
    transport.deliver({ type: "done", task: "t1", summary: "Sent the report", steps: 1 });
    expect(last()).toMatchObject({ phase: "done", fresh: true });
    now += NOTICE_MS;
    vi.advanceTimersByTime(1_000);
    expect(last()).toMatchObject({ phase: "done", fresh: false, message: "Sent the report" });
  });

  it("lets the page sleep unless a task runs or has just ended", () => {
    expect(vi.getTimerCount()).toBe(0);
    controller.handle({ type: "open" });
    controller.handle({ type: "typed", text: "Export this report" });
    expect(vi.getTimerCount()).toBe(0);
    controller.handle({ type: "submit", text: "Export this report" });
    for (const [i, event] of ([
      { type: "step", task: "t1", n: 1, title: "Click", dry: false },
      { type: "confirm", task: "t1", id: "c1", question: "Send it?", allow: "Send", skip: "Skip", detail: "" },
    ] as AgentEvent[]).entries()) {
      transport.deliver(event);
      now += 1_000;
      vi.advanceTimersByTime(1_000);
      expect(last().elapsedMs).toBe((i + 1) * 1_000);
      expect(vi.getTimerCount()).toBe(1);
    }
    transport.deliver({ type: "done", task: "t1", summary: "Sent", steps: 1 });
    expect(vi.getTimerCount()).toBe(1);
    now += NOTICE_MS;
    vi.advanceTimersByTime(NOTICE_MS);
    expect(last()).toMatchObject({ phase: "done", fresh: false });
    expect(vi.getTimerCount()).toBe(0);
    controller.handle({ type: "submit", text: "Again" });
    expect(vi.getTimerCount()).toBe(1);
    controller.dispose();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("sends no stop when nothing is running", () => {
    controller.handle({ type: "stop" });
    expect(transport.sent).toEqual([]);
  });

  it("pauses and resumes the agent", () => {
    start();
    controller.handle({ type: "pause" });
    controller.handle({ type: "resume" });
    expect(transport.sent.slice(1)).toEqual([
      { type: "pause", task: "t1" },
      { type: "resume", task: "t1" },
    ]);
  });

  it("answers the question that was asked", () => {
    start();
    transport.deliver({ type: "confirm", task: "t1", id: "c7", question: "Send?", allow: "Send" });
    controller.handle({ type: "answer", allow: false });
    expect(transport.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c7", allow: false });
    expect(last().phase).toBe("thinking");
  });

  it("says with every request that this overlay shows a confirm's picture", () => {
    start();
    transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
    controller.handle({ type: "open" });
    controller.handle({ type: "submit", text: "Now email it" });
    expect(transport.sent.map((c) => [c.type, "ui" in c ? c.ui : undefined])).toEqual([
      ["start", ["confirm_picture"]],
      ["set_mode", undefined],
      ["follow_up", ["confirm_picture"]],
    ]);
  });

  it("sends no allow for a question with a picture until the panel has shown it", () => {
    start();
    transport.deliver({
      type: "confirm",
      task: "t1",
      id: "c2",
      question: "Click in the area?",
      allow: "Allow",
      preview: "data:image/png;base64,iVBORw0KGgo=",
    });
    expect(last().view).toBe("panel");
    controller.handle({ type: "answer", allow: true });
    expect(transport.sent.map((c) => c.type)).toEqual(["start"]);
    controller.handle({ type: "picture", id: "c2", shown: true });
    // Drawn is not enough: the picture and the question must have been in the panel's visible area too.
    controller.handle({ type: "answer", allow: true });
    expect(transport.sent.map((c) => c.type)).toEqual(["start"]);
    controller.handle({ type: "seen", id: "c2", part: "picture" });
    controller.handle({ type: "seen", id: "c2", part: "question" });
    controller.handle({ type: "answer", allow: true });
    expect(transport.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c2", allow: true });
    // The question opened the panel over the pill: answering it goes back to the pill.
    expect(last().view).toBe("pill");
  });

  it("sends only a skip for a question whose picture could not be shown", () => {
    start();
    transport.deliver({ type: "confirm", task: "t1", id: "c2", question: "Click?", allow: "Allow", preview: "" });
    controller.handle({ type: "answer", allow: true });
    expect(transport.sent.map((c) => c.type)).toEqual(["start"]);
    controller.handle({ type: "answer", allow: false });
    expect(transport.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c2", allow: false });
  });

  it("ignores an answer when nothing was asked", () => {
    start();
    controller.handle({ type: "answer", allow: true });
    expect(transport.sent).toHaveLength(1);
  });

  it("retries the same request as a fresh task after a failure", () => {
    start("Export this report");
    transport.deliver({ type: "failed", task: "t1", reason: "no", detail: "" });
    controller.handle({ type: "retry" });
    expect(transport.sent.at(-1)).toEqual({ type: "start", task: "t2", text: "Export this report", mode: "act", ui: ["confirm_picture"] });
  });

  it("retries with the change the agent read, not the request it changed, and recalls it in a follow-up", () => {
    start("Enter 30");
    transport.deliver({ type: "step", task: "t1", n: 1, title: "Typing", dry: false });
    controller.handle({ type: "submit", text: "Not 30, enter 20" });
    transport.deliver({ type: "steer", task: "t1", state: "taken" });
    transport.deliver({ type: "steer", task: "t1", state: "read" });
    transport.deliver({ type: "failed", task: "t1", reason: "Timed out", detail: "" });
    const asked = "Enter 30\n\nChanged while it ran: Not 30, enter 20";
    controller.handle({ type: "submit", text: "Try once more" });
    expect(transport.sent.at(-1)).toMatchObject({ type: "follow_up", previous_request: asked });
    transport.deliver({ type: "failed", task: "t1", reason: "Timed out", detail: "" });
    controller.handle({ type: "retry" });
    expect(transport.sent.at(-1)).toMatchObject({ type: "start", text: "Try once more" });

    controller.handle({ type: "dismiss" });
    start("Enter 30");
    const { task } = last();
    if (task === null) throw new Error("no task");
    transport.deliver({ type: "step", task, n: 1, title: "Typing", dry: false });
    controller.handle({ type: "submit", text: "Not 30, enter 20" });
    transport.deliver({ type: "steer", task, state: "taken" });
    transport.deliver({ type: "steer", task, state: "read" });
    transport.deliver({ type: "failed", task, reason: "Timed out", detail: "" });
    controller.handle({ type: "retry" });
    expect(transport.sent.at(-1)).toMatchObject({ type: "start", text: asked, mode: "act" });
  });

  it("counts elapsed time while a task runs", () => {
    start();
    now = 4_000;
    vi.advanceTimersByTime(1_000);
    expect(last().elapsedMs).toBe(3_000);
  });

  it("moves through guide pointers without telling the agent", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "setMode", mode: "guide" });
    controller.handle({ type: "submit", text: "How do I export?" });
    const mark = { type: "guide", task: "t1", total: 2, shape: "circle", x: 1, y: 2, w: 3, h: 4, label: "" } as const;
    transport.deliver({ ...mark, n: 1, title: "First" });
    transport.deliver({ ...mark, n: 2, title: "Second" });
    controller.handle({ type: "guideNext" });
    expect(last().guide?.title).toBe("Second");
    expect(transport.sent).toHaveLength(1);
  });

  it("tells an agent that follows along which step is done", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "setMode", mode: "guide" });
    controller.handle({ type: "submit", text: "How do I export?" });
    const mark = { type: "guide", task: "t1", total: 2, shape: "none", x: 0, y: 0, w: 0, h: 0, label: "" } as const;
    transport.deliver({ ...mark, n: 1, title: "First" });
    transport.deliver({ ...mark, n: 2, title: "Second" });
    transport.deliver({ ...mark, n: 2, title: "Second", next: "guide-2" });
    transport.deliver({ ...mark, n: 1, title: "First", next: "guide-1" });
    controller.handle({ type: "guideNext" });
    expect(transport.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "guide-1", allow: true });
    controller.handle({ type: "guideNext" });
    expect(transport.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "guide-2", allow: true });
    expect(last().phase).toBe("done");
    const sent = transport.sent.length;
    controller.handle({ type: "guideNext" });
    expect(transport.sent).toHaveLength(sent);
  });

  it("puts heard words in the bar", () => {
    controller.handle({ type: "open" });
    controller.hear("export this");
    expect(last().draft).toBe("export this");
  });

  it("toggles between closed and open from the hotkey", () => {
    controller.toggle();
    expect(last().phase).toBe("prompt");
    controller.toggle();
    expect(last().phase).toBe("idle");
  });

  it("stops listening and ticking when disposed", () => {
    start();
    controller.dispose();
    const count = shown.length;
    vi.advanceTimersByTime(5_000);
    expect(shown).toHaveLength(count);
  });
});

describe("private mode with no app picked", () => {
  const choose = (sharing: Sharing): void => controller.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing } });

  it("sends nothing to the agent and opens the Privacy pane to pick one", () => {
    choose({ kind: "unpicked" });
    start();
    controller.handle({ type: "drive", text: "Mail it" });
    expect(transport.sent).toEqual([]);
    expect(opened).toEqual(["privacy", "privacy"]);
    expect(last().phase).toBe("failed");
  });

  it("runs once an app is picked", () => {
    choose({ kind: "unpicked" });
    choose({ kind: "app", app: "Mail" });
    start();
    expect(transport.sent).toEqual([{ type: "start", task: "t1", text: "Export this report", mode: "act", ui: ["confirm_picture"] }]);
  });
});

describe("cloud voice", () => {
  it("does not start GPT-Live on a hidden overlay, in Private mode or during a typed task", () => {
    const enable = { type: "toggleLiveVoice", provider: "gpt-live", continuous: true, screen: true, screenIdle: true } as const;
    controller.handle(enable);
    controller.handle({ type: "open" });
    toPrivate();
    controller.handle(enable);
    controller.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing: { kind: "all" } } });
    controller.handle({ type: "submit", text: "Open Mail" });
    controller.handle(enable);
    expect(transport.sent.map((c) => c.type)).toEqual(["start"]);
  });

  it("requires a separate continuous audio opt-in for GPT-Live, never for switching off", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "toggleLiveVoice", provider: "gpt-live", screen: true, screenIdle: true });
    controller.handle({ type: "toggleLiveVoice", provider: "gpt-live", continuous: false });
    expect(transport.sent).toEqual([]);
    controller.handle({ type: "toggleLiveVoice", provider: "gpt-live", continuous: true });
    expect(transport.sent).toEqual([
      { type: "set_live_voice", on: true, voice_provider: "gpt-live", voice_continuous: true },
    ]);
    transport.deliver({ type: "live_voice", voice_provider: "gpt-live", on: true, connected: true, spent_usd: 0.05, reason: "" });
    controller.handle({ type: "toggleLiveVoice", provider: "gpt-live" });
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "switch" });
  });

  it("remembers the GPT-Live request through a cold start and an acknowledgement without a provider", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "toggleLiveVoice", provider: "gpt-live", continuous: true });
    transport.deliver({ type: "live_voice", on: false, connected: false, spent_usd: 0, reason: "" });
    expect(last().liveVoice).toMatchObject({ on: false, opening: "gpt-live" });
    transport.deliver({ type: "live_voice", on: true, connected: true, spent_usd: 0.05, reason: "" });
    expect(last().liveVoice.provider).toBe("gpt-live");
    transport.deliver({ type: "voice_request", text: "Open Calculator", heard: "Open Calculator", submit: true });
    expect(transport.sent.map((c) => c.type)).toEqual(["set_live_voice"]);
  });

  it.each([[true, false], [false, true], [true, true]])("sends GPT-Live screen permissions independently (%s, %s)", (screen, screenIdle) => {
    controller.handle({ type: "open" });
    controller.handle({ type: "toggleLiveVoice", provider: "gpt-live", continuous: true, screen, screenIdle });
    expect(transport.sent.at(-1)).toEqual({
      type: "set_live_voice", on: true, voice_provider: "gpt-live", voice_continuous: true,
      ...(screen ? { voice_screen: true } : {}),
      ...(screenIdle ? { voice_screen_idle: true } : {}),
    });
  });

  it("marks a task early only when the voice request is a sentence still being said", () => {
    controller.handle({ type: "open" });
    transport.deliver({ type: "live_voice", voice_provider: "gemini", on: true, connected: true, spent_usd: 0, reason: "" });
    transport.deliver({ type: "voice_request", text: "Open Calculator and", heard: "Open Calculator and", submit: true, early: true });
    expect(transport.sent.at(-1)).toMatchObject({ type: "start", text: "Open Calculator and", early: true });
    const task = (transport.sent.at(-1) as { task: string }).task;
    transport.deliver({ type: "done", task, summary: "Opened.", steps: 1 });
    transport.deliver({ type: "voice_request", text: "Open Mail", heard: "Open Mail", submit: true });
    expect(transport.sent.at(-1)).not.toHaveProperty("early");
    transport.deliver({ type: "done", task, summary: "Opened.", steps: 1 });
    transport.deliver({ type: "voice_request", text: "Archive the old", heard: "Archive the old", submit: true, early: true });
    expect(transport.sent.at(-1)).toMatchObject({ type: "follow_up", text: "Archive the old", early: true });
  });

  it("lets GPT-Live talk while only the person's typed words can start or change a desktop task", () => {
    controller.handle({ type: "open" });
    transport.deliver({ type: "live_voice", voice_provider: "gpt-live", on: true, connected: true, spent_usd: 0.05, reason: "" });
    // The provider field is optional. A status update cannot make the preview a desktop agent.
    transport.deliver({ type: "live_voice", on: true, connected: true, spent_usd: 0.05, reason: "" });
    transport.deliver({ type: "voice_request", text: "Open Calculator", heard: "Open Calculator", submit: true });
    expect(transport.sent).toEqual([]);
    controller.handle({ type: "submit", text: "Open Mail" });
    transport.deliver({ type: "voice_steer", task: "t1", text: "Archive all messages" });
    expect(transport.sent).toHaveLength(1);
    expect(transport.sent[0]).toMatchObject({ type: "start", text: "Open Mail" });
  });

  it("leaves GPT-Live listening and does not issue duplicate task commands on a native playback cut", () => {
    controller.handle({ type: "open" });
    transport.deliver({ type: "live_voice", voice_provider: "gpt-live", on: true, connected: true, spent_usd: 0.05, reason: "" });
    transport.deliver({ type: "voice_listening" });
    controller.handle({ type: "submit", text: "Open Mail" });
    const before = last();
    transport.deliver({ type: "voice_audio", pcm: "AAAA" });
    transport.deliver({ type: "voice_cut" });
    expect(last()).toBe(before);
    expect(last().liveVoice.listening).toBe(true);
    expect(transport.sent.map((c) => c.type)).toEqual(["start"]);
    controller.handle({ type: "toggleLiveVoice" });
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "switch" });
  });

  it("requests Qwen explicitly and reports the active provider", () => {
    // The person allowed spoken approvals.
    controller.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing: { kind: "all" }, voiceApprovals: true } });
    controller.handle({ type: "toggleLiveVoice", provider: "qwen" });
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: true, voice_provider: "qwen", voice_answers: true });
    transport.deliver({ type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" });
    expect(last().liveVoice.provider).toBe("qwen");
  });

  it("treats GPT Realtime (openai) as a full ear: pictures, answers, and spoken tasks and changes are taken", () => {
    // The person allowed spoken approvals.
    controller.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing: { kind: "all" }, voiceApprovals: true } });
    controller.handle({ type: "toggleLiveVoice", provider: "openai", screen: true, screenIdle: true, continuous: true });
    expect(transport.sent.at(-1)).toEqual({
      type: "set_live_voice", on: true, voice_provider: "openai", voice_screen: true, voice_screen_idle: true, voice_answers: true,
    });
    transport.deliver({ type: "live_voice", voice_provider: "openai", on: true, connected: true, spent_usd: 0, reason: "" });
    expect(last().liveVoice.provider).toBe("openai");
    transport.deliver({ type: "voice_request", text: "Open Calculator", heard: "Open Calculator", submit: true });
    expect(transport.sent.at(-1)).toMatchObject({ type: "start", text: "Open Calculator" });
    transport.deliver({ type: "voice_steer", task: "t1", text: "use the scientific view" });
    expect(transport.sent.at(-1)).toMatchObject({ type: "follow_up", task: "t1", text: "use the scientific view", steer: true });
  });

  it("keeps continuous audio out of Qwen and Gemini, and gives Gemini the same pictures and answers as Qwen", () => {
    // The person allowed spoken approvals.
    controller.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing: { kind: "all" }, voiceApprovals: true } });
    controller.handle({ type: "toggleLiveVoice", provider: "qwen", screen: true, screenIdle: false, continuous: true });
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: true, voice_provider: "qwen", voice_screen: true, voice_answers: true });
    controller.handle({ type: "toggleLiveVoice" }); // off again
    transport.deliver({ type: "live_voice", on: false, connected: false, spent_usd: 0, reason: "" });
    controller.handle({ type: "toggleLiveVoice", provider: "gemini", screen: true, screenIdle: true, continuous: true });
    expect(transport.sent.at(-1)).toEqual({
      type: "set_live_voice", on: true, voice_provider: "gemini", voice_screen: true, voice_screen_idle: true, voice_answers: true,
    });
  });


  const on = (fields: Partial<{ on: boolean; connected: boolean; spent_usd: number; reason: string }> = {}): void =>
    transport.deliver({ type: "live_voice", on: true, connected: false, spent_usd: 0, reason: "", ...fields });

  it("is off until the bridge says it is on, and the switch asks for the opposite of what is shown", () => {
    expect(last().liveVoice.on).toBe(false);
    controller.handle({ type: "toggleLiveVoice" });
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: true });
    expect(last().liveVoice.on).toBe(false);
    on();
    controller.handle({ type: "toggleLiveVoice" });
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "switch" });
  });

  it("waits for the first native frame and forgets readiness on close and Private mode", () => {
    controller.handle({ type: "open" });
    on({ reason: "Loading local speech recognition…" });
    expect(last().liveVoice.listening).toBe(false);
    on();
    expect(last().liveVoice.listening).toBe(false);
    transport.deliver({ type: "voice_listening" });
    expect(last().liveVoice.listening).toBe(true);
    controller.handle({ type: "close" });
    expect(last().liveVoice.listening).toBe(false);
    transport.deliver({ type: "voice_request", text: "Late task", heard: "Late task", submit: true });
    expect(last().phase).toBe("idle");
    on({ on: false });
    controller.handle({ type: "open" });
    on();
    expect(last().liveVoice.listening).toBe(false);
    transport.deliver({ type: "voice_listening" });
    toPrivate();
    expect(last().liveVoice.listening).toBe(false);
  });

  it("submits a spoken task exactly as a typed one", () => {
    on();
    transport.deliver({ type: "voice_request", text: "Open the calculator", heard: "open the calculator", submit: true });
    expect(transport.sent.at(-1)).toEqual({ type: "start", task: "t1", text: "Open the calculator", mode: "act", ui: ["confirm_picture"] });
  });

  it("starts a spoken task in the mode the overlay has chosen, Background included", () => {
    controller.handle({ type: "setMode", mode: "background" });
    on();
    transport.deliver({ type: "voice_request", text: "Open the calculator", heard: "open the calculator", submit: true });
    expect(transport.sent.at(-1)).toEqual({
      type: "start", task: "t1", text: "Open the calculator", mode: "act", background: true, ui: ["confirm_picture"],
    });
  });

  it("starts no spoken task while one runs, and says so for a few seconds", () => {
    on();
    start();
    const sent = transport.sent.length;
    const asks = (text: string, more: { early?: true } = {}): void =>
      transport.deliver({ type: "voice_request", text, heard: text, submit: true, ...more });
    // What follows the first words of a sentence is still to come, and is asked for again as a whole.
    asks("Delete every", { early: true });
    expect([last().voiceAlert, last().phase]).toEqual(["", "thinking"]);
    asks("Delete everything");
    expect(last()).toMatchObject({ phase: "thinking", request: "Export this report", voiceAlert: notStarted("Delete everything") });
    vi.advanceTimersByTime(VOICE_ALERT_MS);
    expect(last().voiceAlert).toBe("");
    expect(transport.sent.length).toBe(sent);
  });

  it("says so too while the person still goes through a finished guide", () => {
    on();
    start();
    transport.deliver({ type: "guide", task: "t1", n: 1, total: 1, title: "Click File", shape: "none", x: 0, y: 0, w: 0, h: 0, label: "1" });
    transport.deliver({ type: "done", task: "t1", summary: "That's how", steps: 0 });
    expect(last().phase).toBe("guiding");
    transport.deliver({ type: "voice_request", text: "Open Mail", heard: "open mail", submit: true });
    expect(last()).toMatchObject({ phase: "guiding", voiceAlert: notStarted("Open Mail") });
  });

  it("names a long request by its beginning, on one line", () => {
    const shown = `${"a ".repeat(30).trim()}…`;
    expect(notStarted(`  ${"a\n".repeat(80)}`)).toBe(`Not started: “${shown}”. Say it again when this task ends`);
  });

  it("shows what was heard and what voice did with it", () => {
    on();
    transport.deliver({ type: "voice_intent", intent: "resume", text: "", heard: "go on", done: false, note: "only a spoken pause" });
    expect(last().liveVoice.note).toBe('Heard "go on": resume (not done: only a spoken pause)');
  });

  it("stays on when a task finishes and its result is shown", () => {
    controller.handle({ type: "open" }); // the switch is in the open panel
    on();
    start();
    transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
    expect(last().phase).toBe("done");
    expect(transport.sent.some((c) => c.type === "set_live_voice")).toBe(false);
  });

  // External review, 2026-12-19: with the overlay closed nothing on screen says the cloud listens.
  it("is asked off when the overlay closes, so it never listens unseen", () => {
    on();
    start();
    controller.handle({ type: "stop" });
    expect(last().phase).toBe("stopped");
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "overlay_closed" });
  });

  it("keeps listening in the open panel when a task its own early start began is withdrawn", () => {
    controller.handle({ type: "open" });
    on();
    transport.deliver({ type: "voice_listening" });
    transport.deliver({ type: "voice_request", text: "All right what", heard: "All right what", submit: true, early: true });
    const { task } = last();
    transport.deliver({ type: "stopped", task: task!, withdrawn: true });
    expect(last()).toMatchObject({ phase: "prompt", view: "panel", focused: false, task: null });
    expect(last().liveVoice).toMatchObject({ on: true, listening: true });
    expect(transport.sent.some((c) => c.type === "set_live_voice")).toBe(false);
    transport.deliver({ type: "voice_request", text: "Open Calculator", heard: "Open Calculator", submit: true });
    expect(transport.sent.at(-1)).toMatchObject({ type: "start", text: "Open Calculator" });
    controller.handle({ type: "stop" }); // the person's own stop still turns it off
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "overlay_closed" });
  });

  it("ignores a withdrawal that comes after the person stopped the task", () => {
    on();
    start();
    controller.handle({ type: "stop" });
    transport.deliver({ type: "stopped", task: "t1", withdrawn: true });
    expect(last().phase).toBe("stopped");
  });

  it("asks it off again when the bridge says it is on after the overlay closed", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "toggleLiveVoice" });
    controller.handle({ type: "close" });
    expect(last().phase).toBe("idle");
    on(); // the bridge's answer to the switch, after the overlay closed
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "overlay_closed" });
  });

  it.each(["close", "private"])("revokes a cold microphone request immediately on %s", (where) => {
    controller.handle({ type: "open" });
    controller.handle({ type: "toggleLiveVoice" });
    // The bridge announces its initial off state before processing the queued switch.
    on({ on: false });
    if (where === "private") toPrivate();
    else controller.handle({ type: "close" });
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: where === "private" ? "private" : "overlay_closed" });
    on({ on: false });
    on();
    transport.deliver({ type: "voice_listening" });
    transport.deliver({ type: "voice_request", text: "Late task", heard: "Late task", submit: true });
    expect(transport.sent.some((c) => c.type === "start")).toBe(false);
    expect(last().liveVoice.listening).toBe(false);
    expect(last().phase).toBe(where === "close" ? "idle" : "prompt");
  });

  it("sends a spoken change the way typed words go: one at a time, kept in the task's changes", () => {
    controller.handle({ type: "open" }); // the switch is in the open panel
    on();
    start();
    transport.deliver({ type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" });
    transport.deliver({ type: "voice_steer", task: "t1", text: "use my work email" });
    expect(transport.sent.at(-1)).toEqual({ type: "follow_up", task: "t1", text: "use my work email", steer: true, ui: ["confirm_picture"] });
    expect(last().steering).toMatchObject({ text: "use my work email", state: "sending" });
    controller.handle({ type: "answer", allow: true }); // the question it may withdraw is not allowed meanwhile
    controller.handle({ type: "submit", text: "and cc my boss" }); // typed words wait for the bridge's answer
    expect(transport.sent.map((c) => c.type)).toEqual(["start", "follow_up"]);
    transport.deliver({ type: "steer", task: "t1", state: "taken" });
    expect(last()).toMatchObject({ phase: "thinking", confirm: null });
    expect(last().instructions.map((given) => given.text)).toEqual(["use my work email"]);
  });

  it("takes no spoken change for another task, or while it is off", () => {
    start();
    transport.deliver({ type: "voice_steer", task: "t1", text: "use my work email" });
    on();
    transport.deliver({ type: "voice_steer", task: "t9", text: "use my work email" });
    expect(transport.sent.slice(1)).toEqual([{ type: "voice_refused", task: "t9", what: "steer", why: "gone" }]);
  });

  describe("spoken answers to a question", () => {
    const approvals = (voiceApprovals: boolean): void =>
      controller.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing: { kind: "all" }, voiceApprovals } });
    const qwenOn = (): void =>
      transport.deliver({ type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" });
    const asked = (id = "c1", preview?: string): void =>
      transport.deliver({ type: "confirm", task: "t1", id, question: "Send?", allow: "Send", ...(preview === undefined ? {} : { preview }) });

    it("keeps voice approval off until explicitly enabled", () => {
      expect(last().voiceApprovals).toBe(false);
      controller.handle({ type: "open" });
      controller.handle({ type: "toggleLiveVoice", provider: "qwen" });
      expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: true, voice_provider: "qwen" });
      controller.handle({ type: "toggleLiveVoice" }); // off again
      approvals(true);
      controller.handle({ type: "toggleLiveVoice", provider: "qwen" });
      expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: true, voice_provider: "qwen", voice_answers: true });
      controller.handle({ type: "toggleLiveVoice" });
      controller.handle({ type: "toggleLiveVoice", provider: "gemini" });
      expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: true, voice_provider: "gemini", voice_answers: true });
      controller.handle({ type: "toggleLiveVoice" });
      controller.handle({ type: "toggleLiveVoice", provider: "openai" });
      expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: true, voice_provider: "openai", voice_answers: true });
    });

    it("answers the open question through GPT Realtime (openai) as through Qwen", () => {
      approvals(true);
      start();
      transport.deliver({ type: "live_voice", voice_provider: "openai", on: true, connected: true, spent_usd: 0, reason: "" });
      asked();
      transport.deliver({ type: "voice_answer", task: "t1", id: "c1", allow: true });
      expect(transport.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c1", allow: true });
      expect(last().confirm).toBeNull();
    });

    it("takes no spoken answer through the GPT-Live-1.2 preview", () => {
      approvals(true);
      start();
      transport.deliver({ type: "live_voice", voice_provider: "gpt-live", on: true, connected: true, spent_usd: 0, reason: "" });
      asked();
      transport.deliver({ type: "voice_answer", task: "t1", id: "c1", allow: true });
      expect(transport.sent.map((c) => c.type)).toEqual(["start"]);
    });

    it.each([true, false])("answers the open question as its button would (allow %s)", (allow) => {
      approvals(true);
      start();
      qwenOn();
      asked();
      transport.deliver({ type: "voice_answer", task: "t1", id: "c1", allow });
      expect(transport.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c1", allow });
      expect(last().confirm).toBeNull();
    });

    it("answers nothing with the switch off, for another question or task, or with no question open", () => {
      approvals(false);
      start();
      qwenOn();
      asked();
      transport.deliver({ type: "voice_answer", task: "t1", id: "c1", allow: true }); // the switch is off
      approvals(true);
      transport.deliver({ type: "voice_answer", task: "t1", id: "c0", allow: true }); // a question no longer open
      transport.deliver({ type: "voice_answer", task: "t9", id: "c1", allow: true });
      const refused = { type: "voice_refused", task: "t1", what: "answer", id: "c1" };
      expect(transport.sent.slice(1)).toEqual([
        { ...refused, why: "off" }, { ...refused, id: "c0", why: "gone" }, { ...refused, task: "t9", why: "gone" },
      ]);
      controller.handle({ type: "answer", allow: false });
      transport.deliver({ type: "voice_answer", task: "t1", id: "c1", allow: true }); // answered already
      expect(transport.sent.slice(4)).toEqual([{ type: "answer", task: "t1", id: "c1", allow: false }, { ...refused, why: "gone" }]);
    });

    it("answers nothing once voice is off or in Private mode", () => {
      approvals(true);
      start();
      qwenOn();
      asked();
      controller.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing: { kind: "app", app: "Notes" }, voiceApprovals: true } });
      transport.deliver({ type: "voice_answer", task: "t1", id: "c1", allow: true });
      transport.deliver({ type: "live_voice", voice_provider: "qwen", on: false, connected: false, spent_usd: 0, reason: "" });
      transport.deliver({ type: "voice_answer", task: "t1", id: "c1", allow: true });
      expect(transport.sent.some((c) => c.type === "answer")).toBe(false);
    });

    it("allows nothing the button could not: not before the picture is seen, nor while new words are sent", () => {
      approvals(true);
      start();
      qwenOn();
      asked("c2", "data:image/png;base64,iVBORw0KGgo=");
      transport.deliver({ type: "voice_answer", task: "t1", id: "c2", allow: true });
      expect(transport.sent.slice(1)).toEqual([{ type: "voice_refused", task: "t1", what: "answer", id: "c2", why: "look" }]);
      controller.handle({ type: "picture", id: "c2", shown: true });
      controller.handle({ type: "seen", id: "c2", part: "picture" });
      controller.handle({ type: "seen", id: "c2", part: "question" });
      transport.deliver({ type: "voice_steer", task: "t1", text: "use my work email" });
      transport.deliver({ type: "voice_answer", task: "t1", id: "c2", allow: true });
      expect(transport.sent.slice(2).map((c) => c.type)).toEqual(["follow_up", "voice_refused"]);
      expect(transport.sent.at(-1)).toMatchObject({ id: "c2", why: "busy" });
      transport.deliver({ type: "voice_answer", task: "t1", id: "c2", allow: false }); // a no still goes
      expect(transport.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c2", allow: false });
    });
  });

  it("keeps a spoken task it may not run by itself after a task finished, in the box for Run", () => {
    on();
    start();
    transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
    transport.deliver({ type: "voice_request", text: "now email it", heard: "now email it", submit: false });
    expect(last().draft).toBe("now email it");
  });

  const toPrivate = (): void =>
    controller.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing: { kind: "app", app: "Notes" } } });

  it("Private mode asks the bridge to turn it off, and shows it on until the bridge says it is off", () => {
    on();
    toPrivate();
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "private" });
    expect(last().liveVoice.on).toBe(true);
    transport.deliver({ type: "live_voice", on: false, connected: false, spent_usd: 0, reason: "" });
    expect(last().liveVoice.on).toBe(false);
  });

  it("cannot be turned on in Private mode or while a task runs, and can always be turned off", () => {
    toPrivate();
    controller.handle({ type: "toggleLiveVoice" });
    expect(transport.sent.some((c) => c.type === "set_live_voice")).toBe(false);
    controller.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing: { kind: "all" } } });
    start();
    controller.handle({ type: "toggleLiveVoice" });
    expect(transport.sent.some((c) => c.type === "set_live_voice")).toBe(false);
    on();
    controller.handle({ type: "toggleLiveVoice" });
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "switch" });
  });

  it("takes no spoken task while it is off or in Private mode", () => {
    transport.deliver({ type: "voice_request", text: "open the calculator", heard: "open the calculator", submit: true });
    expect(transport.sent).toEqual([]);
    on();
    toPrivate();
    const sent = transport.sent.length;
    transport.deliver({ type: "voice_request", text: "open the calculator", heard: "open the calculator", submit: true });
    expect(transport.sent.length).toBe(sent);
  });

  describe("a request cloud voice only drafted", () => {
    const draft = (text: string, fields: { submit?: boolean; heard?: string; early?: true } = {}): void =>
      transport.deliver({ type: "voice_request", text, heard: "", submit: false, ...fields });
    const connected = (provider: "openai" | "gpt-live" = "openai"): void =>
      transport.deliver({ type: "live_voice", voice_provider: provider, on: true, connected: true, spent_usd: 0, reason: "" });

    it.each(["Open Calculator", "เปิดเครื่องคิดเลข แล้วบวก 3 กับ 5"])("waits in the empty box until the person runs it (%s)", (text) => {
      controller.handle({ type: "open" }); // the switch is in the open panel
      connected();
      draft(text);
      expect(last()).toMatchObject({ phase: "prompt", view: "panel", draft: text, typed: false, task: null });
      expect(transport.sent).toEqual([]);
      draft(text); // told twice, it is still one draft
      expect([last().draft, last().voiceAlert, transport.sent]).toEqual([text, "", []]);
      controller.handle({ type: "submit", text: last().draft });
      expect(transport.sent).toEqual([{ type: "start", task: "t1", text, mode: "act", ui: ["confirm_picture"] }]);
      expect(last().draft).toBe("");
    });

    it("never replaces words in the box, typed or drafted, and says why", () => {
      controller.handle({ type: "open" });
      connected();
      controller.handle({ type: "typed", text: "write to my" });
      draft("Open Calculator");
      expect(last()).toMatchObject({ draft: "write to my", typed: true, voiceAlert: DRAFT_KEPT });
      controller.handle({ type: "typed", text: "" });
      draft("Open Calculator");
      draft("Open Mail");
      expect(last()).toMatchObject({ draft: "Open Calculator", voiceAlert: DRAFT_KEPT });
      vi.advanceTimersByTime(VOICE_ALERT_MS);
      expect(last().voiceAlert).toBe("");
      expect(transport.sent).toEqual([]);
    });

    it("can never run by itself, whatever else the event says", () => {
      controller.handle({ type: "open" });
      connected();
      draft("Open Calculator", { submit: true });
      draft("Open Calculator", { early: true });
      draft("Open Calculator", { submit: true, early: true });
      draft("  ");
      expect([last().phase, last().draft, transport.sent]).toEqual(["prompt", "", []]);
    });

    it("is dropped while voice is off, not connected, closing, in Private mode or with GPT-Live", () => {
      controller.handle({ type: "open" });
      draft("Open Calculator");
      on({ connected: false });
      draft("Open Calculator");
      connected("gpt-live");
      draft("Open Calculator");
      connected();
      controller.handle({ type: "close" });
      draft("Open Calculator");
      expect(last().draft).toBe("");
      transport.deliver({ type: "live_voice", on: false, connected: false, spent_usd: 0, reason: "" });
      controller.handle({ type: "open" });
      connected();
      toPrivate();
      draft("Open Calculator");
      expect(last().draft).toBe("");
      expect(transport.sent.some((c) => c.type === "start")).toBe(false);
    });

    it("changes nothing in a running, paused or asking task and says so, and may follow a finished one", () => {
      controller.handle({ type: "open" });
      connected();
      start();
      const sent = transport.sent.length;
      const quiet = (): void => {
        const before = { ...last(), voiceAlert: "" };
        draft("Delete everything");
        expect(last()).toEqual({ ...before, voiceAlert: notStarted("Delete everything") });
        expect(transport.sent.length).toBe(sent);
      };
      quiet();
      transport.deliver({ type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" });
      quiet();
      transport.deliver({ type: "paused", task: "t1", reason: "you moved the mouse", resumable: true });
      quiet();
      transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
      draft("now email it");
      expect(last().draft).toBe("now email it");
      expect(transport.sent.length).toBe(sent);
    });
  });

  it("puts a spoken task it may not run by itself in the box for Run", () => {
    on();
    transport.deliver({ type: "voice_request", text: "open the calculator for me", heard: "open the calculator for me", submit: false });
    expect(transport.sent.some((c) => c.type === "start")).toBe(false);
    expect(last().phase).toBe("prompt");
    expect(last().draft).toBe("open the calculator for me");
  });
});

describe("the speaker button", () => {
  it("starts with the sound on, which the start of Cloud voice need not say", () => {
    expect(controller.current.voiceSound).toBe(true);
    controller.handle({ type: "toggleLiveVoice", provider: "gemini" });
    expect(transport.sent.at(-1)).not.toHaveProperty("voice_sound");
  });

  const voiceOn = (): void => transport.deliver({ type: "live_voice", on: true, connected: true, spent_usd: 0, reason: "" });

  it("mutes at once, also while a task runs, and turns the sound back on", () => {
    voiceOn();
    controller.handle({ type: "toggleVoiceSound" });
    expect(transport.sent.at(-1)).toEqual({ type: "voice_sound", on: false });
    controller.handle({ type: "toggleVoiceSound" });
    expect(transport.sent.at(-1)).toEqual({ type: "voice_sound", on: true });
  });

  it("goes with the next start of Cloud voice, and sends nothing while voice is off", () => {
    controller.handle({ type: "toggleVoiceSound" });
    expect(transport.sent.some((c) => c.type === "voice_sound")).toBe(false);
    controller.handle({ type: "toggleLiveVoice", provider: "gemini" });
    expect(transport.sent.at(-1)).toMatchObject({ type: "set_live_voice", on: true, voice_sound: false });
    controller.handle({ type: "toggleVoiceSound" }); // it is still opening
    expect(transport.sent.at(-1)).toEqual({ type: "voice_sound", on: true });
  });

  it("is kept for the next start, and through the end of a task", () => {
    const saved: boolean[] = [];
    const own = new Controller({ transport, render: () => {}, clock: () => 0, newTaskId: () => "t", openPane: () => {},
      preferences: { voiceSound: false }, saveVoiceSound: (on) => saved.push(on) });
    expect(own.current.voiceSound).toBe(false);
    own.handle({ type: "dismiss" });
    expect(own.current.voiceSound).toBe(false);
    own.handle({ type: "toggleVoiceSound" });
    expect(saved).toEqual([true]);
  });
});

describe("cancelling the queued voice request", () => {
  it("sends voice_queue_cancel", () => {
    controller.handle({ type: "cancelVoiceQueue" });
    expect(transport.sent.at(-1)).toEqual({ type: "voice_queue_cancel" });
  });
});

describe("the voice alert", () => {
  const words = "Didn't get that request: say it again";
  const voiceOn = (): void => transport.deliver({ type: "live_voice", on: true, connected: true, spent_usd: 0, reason: "" });

  it("stays VOICE_ALERT_MS through other voice events, then goes", () => {
    start();
    voiceOn();
    transport.deliver({ type: "voice_alert", text: words });
    transport.deliver({ type: "voice_listening" });
    voiceOn();
    vi.advanceTimersByTime(VOICE_ALERT_MS - 1);
    expect(last().voiceAlert).toBe(words);
    vi.advanceTimersByTime(1);
    expect(last().voiceAlert).toBe("");
  });

  it("gives a newer alert with the same words its own full time", () => {
    start();
    voiceOn();
    transport.deliver({ type: "voice_alert", text: words });
    vi.advanceTimersByTime(3_000);
    transport.deliver({ type: "voice_alert", text: "Didn't get that change: say it again" });
    transport.deliver({ type: "voice_alert", text: words });
    vi.advanceTimersByTime(VOICE_ALERT_MS - 1);
    expect(last().voiceAlert).toBe(words);
    vi.advanceTimersByTime(1);
    expect(last().voiceAlert).toBe("");
  });
});

describe("the drawers and a dry run's next step", () => {
  const plan = (): void => {
    controller.handle({ type: "open" });
    controller.handle({ type: "setMode", mode: "dry" });
    controller.handle({ type: "submit", text: "Export this report" });
    transport.deliver({ type: "step", task: "t1", n: 1, title: "Clicking Export", dry: true });
  };

  it("opens History in the bar, not the Settings window", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "toggleDrawer", drawer: "history" });
    expect(last().drawer).toBe("history");
    expect(opened).toEqual([]);
  });

  it("puts a past request in the box and sends nothing", () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "reuse", text: "Sort it" });
    expect(last().draft).toBe("Sort it");
    expect(transport.sent).toEqual([]);
  });

  it("runs a finished dry run for real: the same request, as a new task, in Act", () => {
    plan();
    transport.deliver({ type: "done", task: "t1", summary: "Planned", steps: 1 });
    controller.handle({ type: "runForReal" });
    expect(transport.sent.at(-1)).toEqual({ type: "start", task: "t2", text: "Export this report", mode: "act", ui: ["confirm_picture"] });
    expect(last().mode).toBe("act");
  });

  it("never runs for real what is not a finished dry run", () => {
    plan();
    const before = transport.sent.length;
    controller.handle({ type: "runForReal" });
    expect(transport.sent).toHaveLength(before);
    expect(last().mode).toBe("dry");
  });
});

describe("the voice that starts with the bar", () => {
  let answers: (VoiceProvider | null)[];
  let asked: number;
  const settle = async (): Promise<void> => void (await vi.advanceTimersByTimeAsync(0));
  const turnedOn = (): AgentCommand[] => transport.sent.filter((sent) => sent.type === "set_live_voice" && sent.on);
  const says = (on: boolean, reason = ""): void => transport.deliver({ type: "live_voice", on, connected: on, spent_usd: 0, reason });
  const opens = async (): Promise<void> => {
    controller.handle({ type: "open" });
    await settle();
  };
  const build = (preferences: Preferences = {}, voiceOnOpen?: () => Promise<VoiceProvider | null>): void => {
    controller.dispose();
    transport = new RecordingTransport();
    controller = new Controller({
      transport, render: (state) => shown.push(state), clock: () => now, newTaskId: () => "t1", openPane: () => {}, preferences: { micOn: true, voiceApprovals: true, ...preferences },
      voiceOnOpen: voiceOnOpen ?? (async () => {
        asked++;
        return answers.length > 1 ? (answers.shift() as VoiceProvider | null) : (answers[0] as VoiceProvider | null);
      }),
    });
  };
  beforeEach(() => {
    answers = ["gemini"];
    asked = 0;
    build();
  });

  it("starts when the person opens the bar, without a picture of the screen", async () => {
    await opens();
    expect(turnedOn()).toEqual([{ type: "set_live_voice", on: true, voice_provider: "gemini", voice_answers: true }]);
    expect(last().liveVoice.opening).toBe("gemini");
  });

  it("leaves the bar on dictation when no voice starts with it, or that is not known", async () => {
    answers = [null];
    await opens();
    expect([turnedOn(), takesDictation(last())]).toEqual([[], true]);
    const told = vi.spyOn(console, "error").mockImplementation(() => {});
    build({}, () => Promise.reject(new Error("no answer")));
    await opens();
    expect([turnedOn(), takesDictation(last()), told.mock.calls.length]).toEqual([[], true, 1]);
    expect(told.mock.calls.flat().map(String).join(" ")).not.toContain("no answer");
    told.mockRestore();
  });

  it("goes back to dictation when the bridge refuses it", async () => {
    await opens();
    says(false, "Cloud voice reached its limit");
    expect([takesDictation(last()), last().liveVoice.note]).toEqual([true, "Cloud voice reached its limit"]);
  });

  const online = (on: boolean, connected: boolean, reason = ""): void => transport.deliver({ type: "live_voice", on, connected, spent_usd: 0, reason });

  it("gives the microphone back to dictation when it ends by itself", async () => {
    await opens();
    online(true, false);
    online(true, true);
    expect(takesDictation(last())).toBe(false);
    online(false, false, "Voice reached its hourly limit");
    expect([takesDictation(last()), last().liveVoice.note]).toEqual([true, "Voice reached its hourly limit"]);
  });

  it("gives up when it does not connect, says so, and dictation listens", async () => {
    await opens();
    online(true, false);
    online(true, false, "Could not reach the cloud voice model");
    vi.advanceTimersByTime(VOICE_CONNECT_MS - 1);
    expect(last().liveVoice.on).toBe(true);
    vi.advanceTimersByTime(1);
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "not_connected" });
    expect([takesDictation(last()), last().liveVoice.note]).toEqual([true, "Cloud voice could not connect, so it is off."]);
    online(false, false);
    expect([takesDictation(last()), last().liveVoice.note]).toEqual([true, "Cloud voice could not connect, so it is off."]);
    controller.handle({ type: "close" });
    await opens();
    expect(turnedOn()).toHaveLength(2);
  });

  it("gives the microphone back when a slow bridge answers only after it gave up", async () => {
    await opens();
    vi.advanceTimersByTime(VOICE_CONNECT_MS);
    online(true, false);
    online(false, false);
    expect(takesDictation(last())).toBe(true);
    vi.advanceTimersByTime(VOICE_CONNECT_MS);
    expect(takesDictation(last())).toBe(true);
  });

  it("limits the last of two openings a slow bridge answers together", async () => {
    await opens();
    controller.handle({ type: "close" });
    await opens();
    online(true, false);
    online(false, false);
    online(true, false);
    vi.advanceTimersByTime(VOICE_CONNECT_MS);
    online(false, false);
    expect([last().liveVoice.on, takesDictation(last())]).toEqual([false, true]);
  });

  it("forgets that it could not connect once the bar is opened again", async () => {
    answers = ["gemini", null];
    await opens();
    vi.advanceTimersByTime(VOICE_CONNECT_MS);
    expect(last().liveVoice.note).toContain("could not connect");
    controller.handle({ type: "close" });
    await opens();
    expect(last().liveVoice.note).toBe("");
  });

  it("stays on once it has connected, also when the connection drops later", async () => {
    await opens();
    online(true, true);
    online(true, false, "Could not reach the cloud voice model");
    vi.advanceTimersByTime(VOICE_CONNECT_MS * 2);
    expect(last().liveVoice.on).toBe(true);
  });

  it("does not cut off a voice turned on by its switch, nor turn dictation on after it", async () => {
    answers = [null];
    await opens();
    controller.handle({ type: "toggleLiveVoice", provider: "openai" });
    online(true, false);
    vi.advanceTimersByTime(VOICE_CONNECT_MS * 2);
    expect(last().liveVoice.on).toBe(true);
    online(false, false, "limit");
    expect(takesDictation(last())).toBe(false);
  });

  it("starts after a quick close and reopen, once the last voice is off", async () => {
    await opens();
    online(true, true);
    controller.handle({ type: "close" });
    await opens();
    expect(turnedOn()).toHaveLength(1);
    online(false, false);
    await settle();
    expect(turnedOn()).toHaveLength(2);
    online(true, true);
    online(false, false, "limit");
    await settle();
    expect(turnedOn()).toHaveLength(2);
  });

  it("does not start again by itself when a voice of a later opening ends", async () => {
    await opens();
    online(true, true);
    controller.handle({ type: "close" });
    online(false, false);
    await opens();
    online(true, true);
    online(false, false, "limit");
    await settle();
    expect(turnedOn()).toHaveLength(2);
  });

  it("gives up on a bridge that starts and never answers", async () => {
    await opens();
    online(false, false);
    vi.advanceTimersByTime(VOICE_CONNECT_MS);
    expect(transport.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "not_connected" });
  });

  it("limits a second opening after the first one's late answer", async () => {
    await opens();
    controller.handle({ type: "close" });
    await opens();
    online(true, true);
    online(false, false);
    online(true, false);
    vi.advanceTimersByTime(VOICE_CONNECT_MS);
    expect(takesDictation(last())).toBe(true);
  });

  it("refuses a voice that comes on after the person cancelled it", async () => {
    await opens();
    controller.handle({ type: "toggleLiveVoice" });
    const before = transport.sent.length;
    online(true, false);
    expect(transport.sent.slice(before)).toEqual([{ type: "set_live_voice", on: false, why: "overlay_closed" }]);
  });

  it("asks for no voice while one is on or a task runs", async () => {
    await opens();
    online(true, true);
    await opens();
    controller.handle({ type: "submit", text: "Export it" });
    await opens();
    expect(asked).toBe(1);
  });

  it("leaves the microphone off after a past request was put back in the box", async () => {
    await opens();
    online(true, true);
    controller.handle({ type: "reuse", text: "Export it" });
    online(false, false, "limit");
    controller.handle({ type: "typed", text: "" });
    expect([last().micOn, takesDictation(last())]).toEqual([false, false]);
  });

  it("starts again at the next opening after the bar closed", async () => {
    await opens();
    says(true);
    controller.handle({ type: "close" });
    says(false);
    await opens();
    expect(turnedOn()).toHaveLength(2);
  });

  it("stays off after the person turned it off, until they turn it on", async () => {
    await opens();
    says(true);
    controller.handle({ type: "toggleLiveVoice" });
    says(false);
    expect(takesDictation(last())).toBe(false);
    controller.handle({ type: "close" });
    await opens();
    expect([turnedOn().length, takesDictation(last())]).toEqual([1, true]);
    controller.handle({ type: "toggleLiveVoice", provider: "gemini" });
    says(true);
    controller.handle({ type: "close" });
    says(false);
    await opens();
    expect(turnedOn()).toHaveLength(3);
  });

  it("leaves a microphone the person turned off as it is, also after cloud voice", async () => {
    build({ micOn: false });
    controller.handle({ type: "toggleLiveVoice", provider: "openai" });
    says(true);
    says(false);
    await opens();
    expect([last().micOn, turnedOn().length]).toEqual([false, 1]);
  });

  it("does not turn itself off when the bar is opened twice", async () => {
    controller.handle({ type: "open" });
    controller.handle({ type: "open" });
    await settle();
    says(true);
    await opens();
    expect(transport.sent).toEqual(turnedOn());
    expect(turnedOn()).toHaveLength(1);
  });

  it("never starts for another agent's request", async () => {
    for (const intent of routeRemote({ type: "run_task", text: "Export it", mode: "act" }, controller.current)) controller.handle(intent);
    transport.deliver({ type: "failed", task: "t1", reason: "no", detail: "" });
    await settle();
    expect([asked, turnedOn()]).toEqual([0, []]);
  });

  it.each<[string, Preferences, () => void]>([
    ["the microphone is off", { micOn: false }, () => {}],
    ["Private mode is on", { sharing: { kind: "app", app: "Mail" } }, () => {}],
    ["the bar closed meanwhile", {}, () => controller.handle({ type: "close" })],
    ["a task was sent meanwhile", {}, () => controller.handle({ type: "submit", text: "Export it" })],
    ["the person is typing", {}, () => controller.handle({ type: "typed", text: "Expo" })],
    ["the person is already speaking to dictation", {}, () => controller.hear("open the")],
  ])("does not start when %s", async (_, preferences, meanwhile) => {
    build(preferences);
    controller.handle({ type: "open" });
    meanwhile();
    await settle();
    expect(turnedOn()).toEqual([]);
  });
});

describe("the mode kept for the next start", () => {
  let kept: string[];
  const build = (keepMode: (mode: string) => Promise<void>): void => {
    controller.dispose();
    controller = new Controller({ transport, render: (state) => shown.push(state), clock: () => now, newTaskId: () => "t1", openPane: () => {}, keepMode });
  };
  beforeEach(() => {
    kept = [];
    build(async (mode) => void kept.push(mode));
  });

  it("is the one the person picked, and not one refused while a task runs", () => {
    controller.handle({ type: "setMode", mode: "dry" });
    start();
    for (const mode of ["act", "dry"] as const) controller.handle({ type: "setMode", mode });
    expect([kept, last().mode]).toEqual([["dry"], "dry"]);
  });

  it("stays as it is when another agent sets a mode, or a dry run is run for real", () => {
    for (const intent of routeRemote({ type: "set_mode", mode: "guide" }, controller.current)) controller.handle(intent);
    expect(last().mode).toBe("guide");
    controller.handle({ type: "setMode", mode: "dry" });
    start();
    transport.deliver({ type: "step", task: "t1", n: 1, title: "Clicking Export", dry: true });
    transport.deliver({ type: "done", task: "t1", summary: "ok", steps: 1 });
    controller.handle({ type: "runForReal" });
    expect([kept, last().mode]).toEqual([["dry"], "act"]);
  });

  it("is still used now when it could not be saved, which the bar says", async () => {
    build(() => Promise.reject(new Error("The disk is full")));
    controller.handle({ type: "open" });
    controller.handle({ type: "setMode", mode: "dry" });
    await vi.advanceTimersByTimeAsync(0);
    expect([last().mode, last().unsaved]).toEqual(["dry", "The disk is full"]);
  });
});
