import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { EVENT_TYPES, isPreviewDataUrl, isScreenText, isTarget, parseEvent, PREVIEW_MAX_LENGTH, serializeCommand } from "../src/core/protocol";

const fixtures = readFileSync(resolve(__dirname, "../protocol/fixtures.jsonl"), "utf8")
  .split("\n")
  .filter((line) => line.trim() !== "")
  .map((line) => ({ line, json: JSON.parse(line) as { dir: string; type: string } }));

describe("parseEvent", () => {
  const events = fixtures.filter((f) => f.json.dir === "event");

  it.each(events)("parses the $json.type fixture", ({ line, json }) => {
    expect(parseEvent(line)?.type).toBe(json.type);
  });

  it("covers every event type with a fixture", () => {
    expect(new Set(events.map((e) => e.json.type))).toEqual(new Set(EVENT_TYPES));
  });

  it("refuses a voice activity it does not know", () => {
    expect(parseEvent('{"dir":"event","type":"voice_activity","state":"humming","text":"","resumes":false}')).toBeNull();
  });

  it.each(["gemini", "qwen", "openai", "openrouter", "gpt-live"])("keeps the active %s voice provider from the bridge", (provider) => {
    const status = { type: "live_voice", on: true, connected: true, spent_usd: 0.07, reason: "", voice_provider: provider };
    expect(parseEvent(JSON.stringify({ dir: "event", ...status }))).toEqual(status);
  });

  it("keeps the early mark of a voice request only when it is true, and of no other event", () => {
    const request = { type: "voice_request", text: "open the", heard: "open the", submit: true };
    const read = (event: object) => parseEvent(JSON.stringify({ dir: "event", ...event }));
    expect(read({ ...request, early: true })).toEqual({ ...request, early: true });
    for (const early of [false, "true", 1]) expect(read({ ...request, early })).toEqual(request);
    expect(read({ type: "resumed", task: "t1", early: true })).toEqual({ type: "resumed", task: "t1" });
  });

  it("keeps the withdrawn mark of a stopped task only when it is true, and of no other event", () => {
    const read = (event: object) => parseEvent(JSON.stringify({ dir: "event", ...event }));
    const stopped = { type: "stopped", task: "t5" };
    expect(read({ ...stopped, withdrawn: true })).toEqual({ ...stopped, withdrawn: true });
    for (const withdrawn of [false, "true", 1]) expect(read({ ...stopped, withdrawn })).toEqual(stopped);
    expect(read({ type: "resumed", task: "t5", withdrawn: true })).toEqual({ type: "resumed", task: "t5" });
  });

  it("keeps the whole mark of an instruction only when it is true, and of no other event", () => {
    const read = (event: object) => parseEvent(JSON.stringify({ dir: "event", ...event }));
    const taken = { type: "steer", task: "t5", state: "taken" };
    expect(read({ ...taken, whole: true })).toEqual({ ...taken, whole: true });
    for (const whole of [false, "true", 1]) expect(read({ ...taken, whole })).toEqual(taken);
    expect(read({ type: "resumed", task: "t5", whole: true })).toEqual({ type: "resumed", task: "t5" });
  });

  it("keeps what a guide that follows along adds, and of no other event", () => {
    const read = (event: object) => parseEvent(JSON.stringify({ dir: "event", ...event }));
    const guide = { type: "guide", task: "t1", n: 1, total: 2, title: "Click File", shape: "none", x: 0, y: 0, w: 0, h: 0, label: "Click File" };
    expect(read({ ...guide, next: "guide-1", acted: true })).toEqual({ ...guide, next: "guide-1", acted: true });
    for (const next of ["", 1, null, {}]) expect(read({ ...guide, next, acted: "yes" })).toEqual(guide);
    expect(read({ type: "resumed", task: "t1", next: "guide-1", acted: true })).toEqual({ type: "resumed", task: "t1" });
  });

  it("returns null for a line that is not JSON", () => {
    expect(parseEvent("Traceback (most recent call last):")).toBeNull();
  });

  it("returns null for an unknown event type", () => {
    expect(parseEvent('{"dir":"event","type":"teleport","task":"t1"}')).toBeNull();
  });

  it("returns null for a command line", () => {
    expect(parseEvent('{"dir":"command","type":"stop","task":"t1"}')).toBeNull();
  });

  it("returns null when a required field is missing", () => {
    expect(parseEvent('{"dir":"event","type":"step","task":"t1","n":1}')).toBeNull();
  });
});

describe("a confirm's preview", () => {
  const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
  const JPEG = "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQ==";
  const confirm = (preview: unknown): string =>
    JSON.stringify({ dir: "event", type: "confirm", task: "t1", id: "c1", question: "Allow clicks here?", allow: "Allow", preview });

  it.each([
    ["a PNG", PNG],
    ["a JPEG", JPEG],
    ["one at the length limit", `data:image/png;base64,${"A".repeat(PREVIEW_MAX_LENGTH - "data:image/png;base64,".length)}`],
  ])("keeps %s", (_name, preview) => {
    expect(isPreviewDataUrl(preview)).toBe(true);
    expect(parseEvent(confirm(preview))).toEqual({
      type: "confirm",
      task: "t1",
      id: "c1",
      question: "Allow clicks here?",
      allow: "Allow",
      preview,
    });
  });

  it.each([
    ["a wrong prefix", "data:image/gif;base64,R0lGODlhAQABAAAAACw="],
    ["a prefix in other case", "DATA:image/png;base64,iVBORw0KGgo="],
    ["a javascript: URL", "javascript:alert(1)"],
    ["a remote URL", "https://example.com/a.png"],
    ["an SVG", "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="],
    ["characters that are not base64", 'data:image/png;base64,iVBOR"onerror="alert(1)'],
    ["a line break in the data", "data:image/png;base64,iVBOR\nw0KGgo="],
    ["no data at all", "data:image/png;base64,"],
    ["one over the length limit", `data:image/png;base64,${"A".repeat(PREVIEW_MAX_LENGTH - "data:image/png;base64,".length + 1)}`],
    ["a number", 42],
    ["an object", { src: PNG }],
    ["null", null],
  ])("never passes on %s, but keeps the question marked as one sent with a picture", (_name, preview) => {
    expect(isPreviewDataUrl(preview)).toBe(false);
    const event = parseEvent(confirm(preview));
    // "" says a picture was sent that may not be shown: the overlay must not offer to allow it.
    expect(event).toEqual({ type: "confirm", task: "t1", id: "c1", question: "Allow clicks here?", allow: "Allow", preview: "" });
  });

  it("is absent from a question sent without one", () => {
    const line = JSON.stringify({ dir: "event", type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" });
    expect(parseEvent(line)).not.toHaveProperty("preview");
  });

  it("is not taken from any other event", () => {
    const line = JSON.stringify({ dir: "event", type: "thinking", task: "t1", preview: PNG });
    expect(parseEvent(line)).toEqual({ type: "thinking", task: "t1" });
  });
});

describe("the model's words beside a question", () => {
  const confirm = (called: unknown): string =>
    JSON.stringify({ dir: "event", type: "confirm", task: "t1", id: "c1", question: "Allow this click?", allow: "Allow", called });

  it("keeps one sentence, also when the client is asked", () => {
    const said = `The model calls this step “${"é".repeat(160)}”.`;
    expect(parseEvent(confirm(said))).toMatchObject({ question: "Allow this click?", called: said });
    const line = fixtures.find((f) => f.line.includes('"called"'))?.line ?? "";
    expect(parseEvent(line)).toMatchObject({ client_form: true, called: "The model calls this step “Open the File menu”." });
  });

  it.each([["nothing", ""], ["a long text", "a".repeat(241)], ["a list", ["Open"]]])("leaves out %s", (_, called) => {
    expect(parseEvent(confirm(called))).not.toHaveProperty("called");
  });
});

describe("a confirm's screen text and target", () => {
  const PNG = "data:image/png;base64,iVBORw0KGgo=";
  const confirm = (extra: Record<string, unknown>): string =>
    JSON.stringify({ dir: "event", type: "confirm", task: "t1", id: "c1", question: "Allow clicks here?", allow: "Allow", ...extra });

  it("keeps up to 8 lines of up to 80 characters, and a target of up to 200", () => {
    const lines = [...Array.from({ length: 7 }, (_, i) => `Row ${i}`), "é".repeat(80)];
    const target = "x".repeat(200);
    expect(parseEvent(confirm({ screen_text: lines, target }))).toMatchObject({ screen_text: lines, target });
    expect(parseEvent(confirm({ screen_text: [] }))).toMatchObject({ screen_text: [] });
  });

  it.each<[string, unknown]>([
    ["9 lines", Array.from({ length: 9 }, () => "a")],
    ["a line of 81 characters", ["x".repeat(81)]],
    ["a line that is not a string", ["ok", 3]],
    ["a string, not a list", "Row 3"],
    ["an object", { 0: "Row 3" }],
    ["null", null],
  ])("drops screen text that is %s, and marks the question's picture as one that cannot be shown", (_name, screen_text) => {
    expect(isScreenText(screen_text)).toBe(false);
    expect(parseEvent(confirm({ screen_text }))).not.toHaveProperty("screen_text");
    // Never "no text": the question says the text is shown, so it cannot be allowed without it.
    expect(parseEvent(confirm({ screen_text, preview: PNG }))).toMatchObject({ preview: "" });
    expect(parseEvent(confirm({ screen_text }))).toMatchObject({ preview: "" });
  });

  it.each<[string, unknown]>([
    ["201 characters", "x".repeat(201)],
    ["a number", 5],
    ["a list", ["the cell"]],
    ["null", null],
  ])("drops a target of %s, and marks the question's picture as one that cannot be shown", (_name, target) => {
    expect(isTarget(target)).toBe(false);
    expect(parseEvent(confirm({ target }))).not.toHaveProperty("target");
    expect(parseEvent(confirm({ target, preview: PNG }))).toMatchObject({ preview: "" });
  });

  it("leaves a question without screen text or a target as it was", () => {
    expect(parseEvent(confirm({}))).not.toHaveProperty("preview");
    expect(parseEvent(confirm({ preview: PNG, screen_text: ["Row 3"], target: "the cell" }))).toMatchObject({ preview: PNG });
  });

  it("is not taken from any other event", () => {
    const line = JSON.stringify({ dir: "event", type: "thinking", task: "t1", screen_text: ["a"], target: "b" });
    expect(parseEvent(line)).toEqual({ type: "thinking", task: "t1" });
  });
});

describe("serializeCommand", () => {
  const commands = fixtures.filter((f) => f.json.dir === "command");

  it.each(commands)("round-trips the $json.type fixture", ({ json }) => {
    const { dir: _dir, ...command } = json as Record<string, unknown> & { dir: string };
    expect(JSON.parse(serializeCommand(command as never))).toEqual(json);
  });
});

describe("hands", () => {
  const hands = (fields: Record<string, unknown>): string =>
    JSON.stringify({ dir: "event", type: "hands", task: "t1", agreement: "a1", ...fields });

  it("keeps busy with its end", () => {
    expect(parseEvent(hands({ state: "busy", until_ms: 1765900030000 }))).toEqual({
      type: "hands",
      task: "t1",
      state: "busy",
      agreement: "a1",
      until_ms: 1765900030000,
    });
  });

  it("reads any state it does not know as free, so the bar is never left unclickable", () => {
    expect(parseEvent(hands({ state: "later" }))).toEqual({ type: "hands", task: "t1", state: "free", agreement: "a1" });
  });

  it("keeps the core's notice on a free", () => {
    expect(parseEvent(hands({ state: "free", notice: "Could not" }))).toMatchObject({ state: "free", notice: "Could not" });
  });

  it("needs the agreement", () => {
    expect(parseEvent(JSON.stringify({ dir: "event", type: "hands", task: "t1", state: "free" }))).toBeNull();
  });

  it("writes hands_ready as the bridge reads it", () => {
    expect(JSON.parse(serializeCommand({ type: "hands_ready", task: "t1", agreement: "a1", ok: false }))).toEqual({
      dir: "command",
      type: "hands_ready",
      task: "t1",
      agreement: "a1",
      ok: false,
    });
  });
});
