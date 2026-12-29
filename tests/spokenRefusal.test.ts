// What the page tells voice when a spoken answer or change does not count, and that nothing else changes by it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentCommand, AgentEvent, VoiceProvider } from "../src/core/protocol";
import type { AskPart, OverlayState, Sharing } from "../src/core/overlayState";
import { answerRefusal, CANNOT_ALLOW, READ_FIRST, steerRefusal } from "../src/core/voiceRefusal";
import { windowEffects } from "../src/core/windowEffects";
import type { AgentTransport, EventListener } from "../src/transport/transport";
import { Controller, PICTURES_SAVE_MS, VOICE_ALERT_MS, type VoiceKeeper } from "../src/ui/controller";
import { cloudLine } from "../src/ui/view";

const PNG = "data:image/png;base64,iVBORw0KGgo=";

class Line implements AgentTransport {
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

let line: Line;
let shown: OverlayState[];
let controller: Controller;
const last = (): OverlayState => shown.at(-1) as OverlayState;

function build(keepVoice?: VoiceKeeper): void {
  line = new Line();
  shown = [];
  let id = 0;
  controller = new Controller({
    preferences: { micOn: true, defaultView: "pill" },
    transport: line, render: (state) => shown.push(state), clock: () => 1_000, newTaskId: () => `t${++id}`, openPane: () => {},
    keepVoice,
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  build();
});
afterEach(() => vi.useRealTimers());

const choose = (voiceApprovals: boolean, sharing: Sharing = { kind: "all" }): void =>
  controller.handle({ type: "setPreferences", chosen: { defaultView: "pill", sharing, voiceApprovals } });
const voice = (on = true, provider: VoiceProvider = "qwen"): void =>
  line.deliver({ type: "live_voice", voice_provider: provider, on, connected: on, spent_usd: 0, reason: "" });
const ask = (id: string, preview?: string): void =>
  line.deliver({ type: "confirm", task: "t1", id, question: "Send it?", allow: "Send", ...(preview === undefined ? {} : { preview }) });
const say = (allow: boolean, id = "c1", task = "t1"): void => line.deliver({ type: "voice_answer", task, id, allow });
const change = (text: string, task = "t1"): void => line.deliver({ type: "voice_steer", task, text });
const see = (id: string, ...parts: AskPart[]): void => parts.forEach((part) => controller.handle({ type: "seen", id, part }));
const refusedAnswer = (why: string, id = "c1") => ({ type: "voice_refused", task: "t1", what: "answer", id, why });
const refusedChange = (why: string, task = "t1") => ({ type: "voice_refused", task, what: "steer", why });

/** A task that runs, with voice on and "Approve confirmations by voice" on, and nothing sent yet. */
function running(provider: VoiceProvider = "qwen"): void {
  choose(true);
  controller.handle({ type: "open" });
  controller.handle({ type: "submit", text: "Email the report" });
  voice(true, provider);
  line.sent.length = 0;
}

describe("a spoken yes to a question that must be read first", () => {
  beforeEach(() => running());

  it.each(["native-visual-7", "native-private-7", "native-recap-7"])("shows %s in the panel instead of allowing it", (id) => {
    ask(id);
    controller.handle({ type: "close" }); // the person collapsed the panel it opened
    expect(last()).toMatchObject({ view: "pill", focused: false });
    const before = last();
    say(true, id);
    expect(line.sent).toEqual([refusedAnswer("look", id)]);
    expect(last()).toMatchObject({ phase: "confirm", view: "panel", voiceAlert: READ_FIRST, confirm: { id, seen: [] } });
    // The person may be typing elsewhere: a key meant for that app must not answer the question.
    expect(last().focused).toBe(false);
    expect(windowEffects(before, last())).toEqual([]);
    say(true, id); // said again, still unread
    expect(line.sent.map((sent) => sent.type)).toEqual(["voice_refused", "voice_refused"]);
    see(id, "question");
    say(true, id);
    expect(line.sent.at(-1)).toEqual({ type: "answer", task: "t1", id, allow: true });
    expect(last()).toMatchObject({ phase: "thinking", view: "pill" });
  });

  it("asks for the picture and the words of a question sent with one", () => {
    ask("c1", PNG);
    for (const seen of [() => {}, () => controller.handle({ type: "picture", id: "c1", shown: true }), () => see("c1", "picture")]) {
      seen();
      say(true);
      expect(line.sent.at(-1)).toEqual(refusedAnswer("look"));
    }
    see("c1", "question");
    say(true);
    expect(line.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c1", allow: true });
  });

  it("asks for the text of the window too before repeated clicks in an area", () => {
    const id = "native-private-area-1";
    line.deliver({ type: "confirm", task: "t1", id, question: "Click in this area?", allow: "Click", preview: PNG,
      screen_text: ["Score 12"], target: "the lit cell" });
    controller.handle({ type: "picture", id, shown: true });
    for (const part of ["question", "picture"] as const) {
      see(id, part);
      say(true, id);
      expect(line.sent.at(-1)).toEqual(refusedAnswer("look", id));
    }
    see(id, "screenText");
    say(true, id);
    expect(line.sent.at(-1)).toEqual({ type: "answer", task: "t1", id, allow: true });
  });

  it("does not say that a question whose picture is missing can be allowed", () => {
    ask("c1", ""); // sent with a picture that may not be shown
    say(true);
    expect(line.sent).toEqual([refusedAnswer("look")]);
    expect(last().voiceAlert).toBe(CANNOT_ALLOW);
    say(false);
    expect(line.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c1", allow: false });
  });

  it("takes a no at once, unread or not", () => {
    ask("native-visual-1", PNG);
    say(false, "native-visual-1");
    expect(line.sent).toEqual([{ type: "answer", task: "t1", id: "native-visual-1", allow: false }]);
    expect(last().voiceAlert).toBe("");
  });

  it("says so for its usual time, on the open panel too", () => {
    voice();
    line.deliver({ type: "voice_listening" });
    ask("c1", PNG);
    say(true);
    expect(cloudLine(last())).toMatch(/^Read the question in the panel first\. Then say yes or press Allow\. Cloud voice on/);
    vi.advanceTimersByTime(VOICE_ALERT_MS - 1);
    expect(last().voiceAlert).toBe(READ_FIRST);
    vi.advanceTimersByTime(1);
    expect(last().voiceAlert).toBe("");
  });

  it("takes the notice away with its question", () => {
    ask("c1", PNG);
    say(true);
    ask("c2"); // the task asks something else
    expect(last().voiceAlert).toBe("");
    say(true, "c2");
    expect(line.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c2", allow: true });
  });

  it("leaves another notice of voice alone when a question goes", () => {
    ask("c1");
    line.deliver({ type: "voice_alert", text: "Say it again" });
    say(true);
    expect(last()).toMatchObject({ phase: "thinking", voiceAlert: "Say it again" });
  });
});

describe("why a spoken answer does not count", () => {
  beforeEach(() => running());

  it("busy: a change that may withdraw the question is on its way, whatever was read", () => {
    ask("c1");
    controller.handle({ type: "submit", text: "Use my work email" });
    say(true);
    expect(line.sent.map((sent) => sent.type)).toEqual(["follow_up", "voice_refused"]);
    expect(line.sent.at(-1)).toEqual(refusedAnswer("busy"));
    expect(last()).toMatchObject({ view: "pill", voiceAlert: "" });
    say(false);
    expect(line.sent.at(-1)).toEqual({ type: "answer", task: "t1", id: "c1", allow: false });
  });

  it("gone: another question or task, no question, or a paused one", () => {
    say(true);
    ask("c2");
    say(true);
    say(false);
    say(true, "c2", "t9");
    expect(line.sent).toEqual([refusedAnswer("gone"), refusedAnswer("gone"), refusedAnswer("gone"), { ...refusedAnswer("gone", "c2"), task: "t9" }]);
    line.deliver({ type: "paused", task: "t1", reason: "Paused", resumable: true });
    say(true, "c2");
    expect(line.sent.at(-1)).toEqual(refusedAnswer("gone", "c2"));
    expect(last().phase).toBe("paused");
  });

  it("off: the switch in Settings is off, whether the answer is yes or no", () => {
    ask("c1");
    choose(false);
    say(true);
    say(false);
    expect(line.sent).toEqual([refusedAnswer("off"), refusedAnswer("off")]);
  });

  it("off: Private mode, also before voice has gone off", () => {
    ask("c1");
    const state: OverlayState = { ...last(), sharing: { kind: "app", app: "Notes" } };
    expect([answerRefusal(state, "t1", "c1", true), answerRefusal(state, "t1", "c1", false)]).toEqual(["off", "off"]);
    expect(steerRefusal(state, "t1", "Use my work email")).toBe("off");
    expect(answerRefusal(last(), "t1", "c1", true)).toBeNull();
  });

  it.each<[string, () => void]>([
    ["voice is off", () => voice(false)],
    ["the person turned it off", () => controller.handle({ type: "toggleLiveVoice" })],
    ["Private mode was chosen", () => choose(true, { kind: "app", app: "Notes" })],
    ["the GPT-Live preview talks", () => voice(true, "gpt-live")],
  ])("says nothing at all when %s", (_when, happens) => {
    ask("c1", PNG);
    happens();
    line.sent.length = 0;
    say(true);
    say(false);
    change("Use my work email");
    expect(line.sent).toEqual([]);
    expect(last().voiceAlert).toBe("");
  });
});

describe("why a spoken change does not count", () => {
  beforeEach(() => running());

  it("busy: the change before it is not answered yet, and stays", () => {
    change("Use my work email");
    change("and copy my boss");
    expect(line.sent.map((sent) => sent.type)).toEqual(["follow_up", "voice_refused"]);
    expect(line.sent.at(-1)).toEqual(refusedChange("busy"));
    expect(last().steering).toMatchObject({ text: "Use my work email", state: "sending" });
  });

  it("gone: another task, nothing said, or a task that takes no change", () => {
    change("Use my work email", "t9");
    change("  ");
    line.deliver({ type: "done", task: "t1", summary: "Sent", steps: 1 });
    change("Use my work email");
    expect(line.sent).toEqual([refusedChange("gone", "t9"), refusedChange("gone"), refusedChange("gone")]);
    expect(last().phase).toBe("done");
  });

  it("never carries what was said", () => {
    change("Use my work email");
    change("the code is 4711");
    expect(JSON.stringify(line.sent.at(-1))).not.toContain("4711");
  });
});

describe("the voice switch and the picture boxes", () => {
  let settle: { done: () => void; fail: (why: Error) => void }[];
  let kept: string[];

  beforeEach(() => {
    settle = [];
    kept = [];
    build({
      on: async (source) => void kept.push(String(source)),
      pictures: () => new Promise<void>((done, fail) => void settle.push({ done, fail })),
    });
    controller.handle({ type: "open" });
  });

  const tick = (task: boolean): void => controller.handle({ type: "keepPictures", provider: "gemini", pictures: { task, idle: false } });
  const flip = (screen = true): void => controller.handle({ type: "toggleLiveVoice", provider: "gemini", screen, screenIdle: false });
  const on = { type: "set_live_voice", on: true, voice_provider: "gemini", voice_screen: true };
  const saved = async (): Promise<void> => void (await vi.advanceTimersByTimeAsync(0));

  it("sends the switch at once when nothing is being saved", async () => {
    flip();
    expect(line.sent).toEqual([on]);
    tick(true);
    settle[0]?.done();
    await saved();
    controller.handle({ type: "toggleLiveVoice" }); // off
    flip();
    expect(line.sent).toEqual([on, { type: "set_live_voice", on: false, why: "switch" }, on]);
  });

  it("waits for every save on its way, and shows that voice is starting", async () => {
    tick(false);
    tick(true);
    flip();
    expect(last().liveVoice.opening).toBe("gemini");
    settle[1]?.done();
    await saved();
    expect(line.sent).toEqual([]);
    settle[0]?.done();
    await saved();
    expect(line.sent).toEqual([on]);
    await vi.advanceTimersByTimeAsync(PICTURES_SAVE_MS);
    expect(line.sent).toEqual([on]); // once
  });

  it("goes on after a save that failed: the core compares and says why", async () => {
    tick(true);
    flip();
    settle[0]?.fail(new Error("disk full"));
    await saved();
    expect(line.sent).toEqual([on]);
    expect(last().unsaved).toBe("disk full");
  });

  it("does not wait for ever", async () => {
    tick(true);
    flip();
    await vi.advanceTimersByTimeAsync(PICTURES_SAVE_MS - 1);
    expect(line.sent).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(line.sent).toEqual([on]);
  });

  it.each<[string, () => void]>([
    ["cancelled", () => controller.handle({ type: "toggleLiveVoice" })],
    ["the bar is closed", () => controller.handle({ type: "close" })],
    ["Private mode is chosen", () => choose(true, { kind: "app", app: "Notes" })],
    ["a task starts", () => controller.handle({ type: "submit", text: "Email the report" })],
    ["the overlay goes away", () => controller.dispose()],
  ])("turns nothing on when, meanwhile, %s", async (_when, happens) => {
    tick(true);
    flip();
    happens();
    settle[0]?.done();
    await vi.advanceTimersByTimeAsync(PICTURES_SAVE_MS);
    expect(line.sent.filter((sent) => sent.type === "set_live_voice")).toEqual([]);
    expect(last().liveVoice).toMatchObject({ on: false });
    expect(last().liveVoice.opening).toBeUndefined();
  });

  it("takes the choices as they are when it goes, so a mute made while it waits holds", async () => {
    tick(true);
    flip();
    controller.handle({ type: "toggleVoiceSound" });
    expect(line.sent).toEqual([]); // a line to no bridge would start one
    settle[0]?.done();
    await saved();
    expect(line.sent).toEqual([{ ...on, voice_sound: false }]);
  });

  it("turns off without waiting", () => {
    flip();
    voice(true, "gemini");
    tick(true);
    controller.handle({ type: "toggleLiveVoice" });
    expect(line.sent.at(-1)).toEqual({ type: "set_live_voice", on: false, why: "switch" });
  });
});
