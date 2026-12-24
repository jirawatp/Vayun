import { describe, expect, it, vi } from "vitest";
import { initialState, reduce, type OverlayInput, type OverlayState } from "../src/core/overlayState";
import type { AgentCommand, AgentEvent } from "../src/core/protocol";
import { Controller } from "../src/ui/controller";
import { NativeSpeechSource, speechLocale, tooShortToRun, VoiceLink, type SpeechSource, type VoiceShell } from "../src/ui/voice";

class FakeSpeech implements SpeechSource {
  listening = false;
  starts = 0;
  onText: ((text: string, final: boolean) => void) | null = null;
  readonly available: boolean;
  constructor(available = true) {
    this.available = available;
  }
  start(onText: (text: string, final: boolean) => void): void {
    this.listening = true;
    this.starts++;
    this.onText = onText;
  }
  stop(): void {
    this.listening = false;
    this.onText = null;
  }
  say(text: string, final: boolean): void {
    this.onText?.(text, final);
  }
}

const state = (inputs: OverlayInput[]): OverlayState => inputs.reduce(reduce, initialState({ micOn: true }));
const prompt = state([{ type: "ui/open" }]);
const promptMicOff = state([{ type: "ui/open" }, { type: "ui/toggleMic" }]);

function link(source = new FakeSpeech()) {
  const heard: string[] = [];
  const submitted: string[] = [];
  const held: string[] = [];
  const voice = new VoiceLink(source, {
    heard: (text) => heard.push(text),
    submit: (text) => submitted.push(text),
    held: (text) => held.push(text),
  });
  return { source, voice, heard, submitted, held };
}

describe("VoiceLink", () => {
  it("starts listening over when My language changes, in the new language", () => {
    const { source, voice } = link();
    voice.update(prompt);
    voice.update(prompt);
    expect(source.starts).toBe(1);
    voice.relisten(prompt);
    expect([source.starts, source.listening]).toEqual([2, true]);
    voice.relisten(promptMicOff);
    expect([source.starts, source.listening]).toEqual([2, false]);
  });

  it("listens while the prompt is open and the mic is on", () => {
    const { source, voice } = link();
    voice.update(prompt);
    expect(source.listening).toBe(true);
  });

  it("releases local dictation while cloud voice owns the microphone", () => {
    const { source, voice } = link();
    voice.update(prompt);
    voice.update({ ...prompt, liveVoice: { ...prompt.liveVoice, on: true } });
    expect(source.listening).toBe(false);
    voice.update(prompt);
    expect(source.listening).toBe(true);
  });

  it("stops local dictation before GPT-Live acknowledges the request and ignores late transcripts", () => {
    const { source, voice, submitted, heard } = link();
    voice.update(prompt);
    const delayed = source.onText!;
    const opening = reduce(prompt, { type: "ui/openingVoice", provider: "gpt-live" });
    voice.update(opening);
    delayed("Open Mail", true);
    expect(submitted).toEqual([]);
    expect(source.listening).toBe(false);
    voice.update(reduce(opening, { type: "ui/openingVoice", provider: null }));
    delayed("Old draft", false);
    delayed("Delete the draft", true);
    source.say("Open Notes", true);
    expect(heard).toEqual([]);
    expect(submitted).toEqual(["Open Notes"]);
  });

  it.each(["gemini", "qwen"] as const)("keeps local dictation until %s confirms", (provider) => {
    const { source, voice } = link();
    voice.update(prompt);
    voice.update(reduce(prompt, { type: "ui/openingVoice", provider }));
    expect(source.listening).toBe(true);
  });

  it("does not listen with the mic off", () => {
    const { source, voice } = link();
    voice.update(promptMicOff);
    expect(source.listening).toBe(false);
  });

  it("stops listening when the prompt closes", () => {
    const { source, voice } = link();
    voice.update(prompt);
    voice.update(initialState());
    expect(source.listening).toBe(false);
  });

  it("starts only once while the prompt stays open", () => {
    const { source, voice } = link();
    voice.update(prompt);
    voice.update(reduce(prompt, { type: "heard", task: "", text: "exp", final: false }));
    expect(source.starts).toBe(1);
  });

  it("shows words as they are heard", () => {
    const { source, voice, heard } = link();
    voice.update(prompt);
    source.say("export this", false);
    expect(heard).toEqual(["export this"]);
  });

  it("runs what was said once the sentence is finished", () => {
    const { source, voice, submitted } = link();
    voice.update(prompt);
    source.say("export this report", true);
    expect(submitted).toEqual(["export this report"]);
  });

  it("ignores a finished sentence that is only silence", () => {
    const { source, voice, submitted } = link();
    voice.update(prompt);
    source.say("   ", true);
    expect(submitted).toEqual([]);
  });

  it("does not run a new task that is a single word: it stays in the entry, with a note, to run or change", () => {
    // Seen on a Mac whose recognizer was Chinese: an English task sentence came out as "英语" and ran as the task.
    const { source, voice, submitted, heard, held } = link();
    voice.update(prompt);
    source.say("英语。", true);
    expect(submitted).toEqual([]);
    expect(heard).toEqual(["英语。"]);
    expect(held).toEqual(["英语。"]);
    expect(voice.held).toContain("\u201c英语。\u201d");
    // The next sentence is taken as usual, and the note goes.
    source.say("export this report", true);
    expect(submitted).toEqual(["export this report"]);
    expect(voice.held).toBeNull();
  });

  it("lets the note go when the prompt closes", () => {
    const { source, voice } = link();
    voice.update(prompt);
    source.say("Stop", true);
    expect(voice.held).not.toBeNull();
    voice.update(initialState());
    expect(voice.held).toBeNull();
  });

  const ended = { done: { type: "done", task: "t1", summary: "Saved", steps: 1 }, failed: { type: "failed", task: "t1", reason: "No", detail: "" } } as const;
  const running: OverlayInput[] = [{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "export this", at: 0 }];

  it.each(["done", "failed"] as const)("listens for a follow-up once the person opens the panel of a %s task", (how) => {
    const { source, voice, submitted } = link();
    const over = state([...running, ended[how]]);
    voice.update(over);
    expect(source.listening).toBe(false);
    voice.update(reduce(over, { type: "ui/open" }));
    source.say("now email it", true);
    expect(submitted).toEqual(["now email it"]);
  });

  it("does not listen on its own when a task ends in a panel nobody opened", () => {
    const { source, voice } = link();
    voice.update([...running, ended.done].reduce(reduce, initialState({ defaultView: "panel", micOn: true })));
    expect(source.listening).toBe(false);
  });

  it("waits for the person to open the panel or click the mic after the end, though the panel was open before it", () => {
    const { source, voice } = link();
    const over = state([...running, { type: "ui/open" }, ended.done]);
    voice.update(over);
    expect([over.focused, source.listening]).toEqual([true, false]);
    voice.update(reduce(over, { type: "ui/open" }));
    expect(source.listening).toBe(true);
  });

  it.each([[prompt], [state([...running, ended.done, { type: "ui/open" }])]])("leaves text the person typed alone, and listens once the box is empty", (open) => {
    const { source, voice } = link();
    voice.update(open);
    const typing = reduce(open, { type: "ui/typed", text: "in colour" });
    voice.update(typing);
    expect(source.listening).toBe(false);
    expect(reduce(typing, { type: "heard", task: "", text: "so anyway", final: false }).draft).toBe("in colour");
    voice.update(reduce(typing, { type: "ui/typed", text: "" }));
    expect(source.listening).toBe(true);
  });

  it("does not listen while a task runs, with the panel open", () => {
    const { source, voice } = link();
    voice.update(state([...running, { type: "ui/open" }]));
    expect(source.listening).toBe(false);
  });

  it("stops listening for a follow-up when the panel goes back to the pill or the mic goes off", () => {
    const open = state([...running, ended.done, { type: "ui/open" }]);
    for (const action of [{ type: "ui/close" }, { type: "ui/toggleMic" }] as const) {
      const { source, voice } = link();
      voice.update(open);
      expect(source.listening).toBe(true);
      voice.update(reduce(open, action));
      expect(source.listening).toBe(false);
    }
  });

  it("does nothing when speech is not available", () => {
    const { source, voice } = link(new FakeSpeech(false));
    voice.update(prompt);
    expect(source.listening).toBe(false);
    expect(voice.available).toBe(false);
  });
});

describe("dictation through the bar", () => {
  it("sends a second spoken sentence as a follow-up of the finished task", () => {
    const sent: AgentCommand[] = [];
    let agent: (event: AgentEvent) => void = () => {};
    const source = new FakeSpeech();
    const voice = new VoiceLink(source, {
      heard: (text) => bar.hear(text),
      submit: (text) => bar.handle({ type: "submit", text }),
    });
    const bar: Controller = new Controller({
      preferences: { micOn: true },
      transport: { send: (command) => void sent.push(command), onEvent: (handler) => { agent = handler; return () => {}; } },
      render: (shown) => voice.update(shown),
      clock: () => 0,
      newTaskId: () => "t1",
      openPane: () => {},
    });
    bar.toggle();
    source.say("open the calculator", true);
    agent({ type: "done", task: "t1", summary: "It is open", steps: 1 });
    bar.toggle();
    source.say("now multiply twelve by seven", true);
    bar.dispose();
    expect(sent).toMatchObject([
      { type: "start", task: "t1", text: "open the calculator" },
      { type: "set_mode", mode: "act" },
      { type: "follow_up", task: "t1", text: "now multiply twelve by seven" },
    ]);
  });
});

describe("tooShortToRun", () => {
  it("holds one word, or two characters or fewer of Chinese, Japanese or Korean", () => {
    for (const text of ["英语", "英语。", "Stop", "  export. ", "关机", "はい", "네"]) expect([text, tooShortToRun(text)]).toEqual([text, true]);
  });

  it("runs two words or more, or three characters or more", () => {
    for (const text of ["Open Safari", "下一步", "打开QQ", "打开备忘录。", "open notes", "メールを開く"]) {
      expect([text, tooShortToRun(text)]).toEqual([text, false]);
    }
  });
});

describe("speechLocale", () => {
  it("listens in the system's locale on Automatic, as before", () => {
    expect(speechLocale("auto", "zh-TW")).toBe("zh-TW");
    expect(speechLocale(undefined, "en-GB")).toBe("en-GB");
  });

  it("listens in the picked language, with the system's region when the system speaks it", () => {
    expect(speechLocale("en", "en-GB")).toBe("en-GB");
    expect(speechLocale("en", "zh-CN")).toBe("en-US");
    expect(speechLocale("fr", "fr-CA")).toBe("fr-CA");
    expect(speechLocale("ja", "en-US")).toBe("ja-JP");
    expect(speechLocale("th", "en-US")).toBe("th-TH");
  });

  it("listens for Simplified Chinese when it is picked, whatever the system's Chinese", () => {
    expect(speechLocale("zh-CN", "zh-TW")).toBe("zh-CN");
    expect(speechLocale("zh-CN", "en-US")).toBe("zh-CN");
  });
});

describe("WebSpeechSource", () => {
  it("listens in the locale given when it starts, not when it was made", async () => {
    const { WebSpeechSource } = await import("../src/ui/voice");
    const made: { lang: string }[] = [];
    class Recognition {
      lang = "";
      continuous = true;
      interimResults = false;
      onresult = null;
      onend = null;
      constructor() {
        made.push(this);
      }
      start() {}
      stop() {}
    }
    let locale = "en-US";
    const source = new WebSpeechSource({ webkitSpeechRecognition: Recognition }, () => locale);
    locale = "zh-CN";
    source.start(() => {});
    expect(made[0]?.lang).toBe("zh-CN");
  });


  it("is unavailable where the web view has no speech recognition", async () => {
    const { WebSpeechSource } = await import("../src/ui/voice");
    expect(new WebSpeechSource({}).available).toBe(false);
  });

  it("joins the results into one line and reports when it is final", async () => {
    const { WebSpeechSource } = await import("../src/ui/voice");
    let instance: { onresult: (e: unknown) => void } | null = null;
    class Recognition {
      continuous = true;
      interimResults = false;
      lang = "";
      onresult: ((e: unknown) => void) | null = null;
      onend = null;
      constructor() {
        instance = this as never;
      }
      start() {}
      stop() {}
    }
    const source = new WebSpeechSource({ webkitSpeechRecognition: Recognition });
    const seen: [string, boolean][] = [];
    source.start((text, final) => seen.push([text, final]));
    const results = [{ isFinal: false, 0: { transcript: "export " } }, { isFinal: true, 0: { transcript: "this" } }];
    (instance as unknown as { onresult: (e: unknown) => void }).onresult({ resultIndex: 0, results });
    expect(seen).toEqual([["export this", true]]);
  });
});

class FakeShell {
  calls: [string, Record<string, unknown> | undefined][] = [];
  handlers = new Map<string, (payload: unknown) => void>();
  status: unknown = { available: true, reason: null };
  invoke(command: string, args?: Record<string, unknown>): Promise<unknown> {
    this.calls.push([command, args]);
    return Promise.resolve(command === "voice_status" ? this.status : null);
  }
  listen(event: string, handler: (payload: unknown) => void): () => void {
    this.handlers.set(event, handler);
    return () => this.handlers.delete(event);
  }
  emit(event: string, payload: unknown): void {
    this.handlers.get(event)?.(payload);
  }
}

describe("NativeSpeechSource", () => {
  it("keeps arbitrary driver errors out of the console", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const refusing: VoiceShell = { invoke: async () => { throw new Error("private driver details"); }, listen: () => () => {} };
      const source = new NativeSpeechSource(refusing, { available: true, reason: null }, "en-US");
      source.start(() => {});
      await expect.poll(() => source.stopped).not.toBeNull();
      expect(warn.mock.calls.flat().map(String).join(" ")).not.toContain("private driver details");
    } finally {
      warn.mockRestore();
    }
  });

  it("says so when the app cannot start listening, unless it was stopped meanwhile", async () => {
    const refusing: VoiceShell = { invoke: async (command) => { if (command === "voice_start") throw new Error("no"); }, listen: () => () => {} };
    const source = new NativeSpeechSource(refusing, { available: true, reason: null }, "en-US");
    const ended: string[] = [];
    source.start(() => {}, (reason) => ended.push(reason));
    source.stop();
    await new Promise((done) => setTimeout(done, 0));
    expect([ended, source.stopped]).toEqual([[], null]);
    source.start(() => {}, (reason) => ended.push(reason));
    await new Promise((done) => setTimeout(done, 0));
    expect(ended).toEqual(["Dictation did not start. Turn the mic off and on to try again. You can type instead."]);
    expect([source.stopped, source.available]).toEqual([ended[0], true]);
    source.start(() => {});
    await new Promise((done) => setTimeout(done, 0));
    expect(source.stopped).toBe(ended[0]);
  });

  it("asks the app to listen in the bar's language and passes on what it hears", async () => {
    const shell = new FakeShell();
    const source = new NativeSpeechSource(shell, { available: true, reason: null }, "zh-CN");
    const seen: [string, boolean][] = [];
    source.start((text, final) => seen.push([text, final]));
    shell.emit("voice-text", { text: "打开备忘录", final: false });
    shell.emit("voice-text", { text: "打开备忘录。", final: true });
    expect(shell.calls).toEqual([["voice_start", { locale: "zh-CN" }]]);
    expect(seen).toEqual([["打开备忘录", false], ["打开备忘录。", true]]);
  });

  it("listens in My language as it is when listening starts", async () => {
    const { NativeSpeechSource } = await import("../src/ui/voice");
    const shell = new FakeShell();
    let locale = "en-US";
    const source = new NativeSpeechSource(shell, { available: true, reason: null }, () => locale);
    locale = "zh-CN";
    source.start(() => {});
    expect(shell.calls).toEqual([["voice_start", { locale: "zh-CN" }]]);
  });

  it("says when the app refuses to listen in My language, and asks again once the language changes", async () => {
    const { NativeSpeechSource } = await import("../src/ui/voice");
    const shell = new FakeShell();
    const refused = "macOS has no speech recognition for xx-XX. Type instead.";
    shell.invoke = (command: string, args?: Record<string, unknown>) => {
      shell.calls.push([command, args]);
      if (command === "voice_start" && args?.["locale"] === "xx-XX") return Promise.reject(refused);
      return Promise.resolve(command === "voice_status" ? { available: true, reason: null } : null);
    };
    let locale = "xx-XX";
    const source = new NativeSpeechSource(shell, { available: true, reason: null }, () => locale);
    const ended: string[] = [];
    source.start(() => {}, (reason) => ended.push(reason));
    await new Promise((resolve) => setTimeout(resolve, 0));
    const notStarted = "Dictation did not start. Turn the mic off and on to try again. You can type instead.";
    expect(ended).toEqual([notStarted]);
    expect(source.stopped).toBe(notStarted);
    locale = "en-US";
    await source.refresh();
    expect([source.available, source.stopped]).toEqual([true, null]);
    expect(shell.calls.at(-1)).toEqual(["voice_status", { locale: "en-US" }]);
  });

  it("stops the app listening and hears nothing after", async () => {
    const shell = new FakeShell();
    const source = new NativeSpeechSource(shell, { available: true, reason: null }, "en-US");
    const seen: string[] = [];
    source.start((text) => seen.push(text));
    source.stop();
    shell.emit("voice-text", { text: "late", final: true });
    expect(shell.calls.map(([command]) => command)).toEqual(["voice_start", "voice_stop"]);
    expect(seen).toEqual([]);
    source.stop();
    expect(shell.calls).toHaveLength(2);
  });

  it("after a lasting stop, turns voice off, says why and tells the bar", async () => {
    const shell = new FakeShell();
    const source = new NativeSpeechSource(shell, { available: true, reason: null }, "zh-CN");
    const ended: string[] = [];
    const voice = new VoiceLink(source, { heard: () => {}, submit: () => {}, ended: (why) => ended.push(why) });
    voice.update(prompt);
    const why = "Dictation is off on this Mac. Turn it on in System Settings → Keyboard → Dictation, then reopen Vayun. You can type instead.";
    shell.emit("voice-ended", { reason: why, kind: "lasting" });
    expect(ended).toEqual([why]);
    expect([source.available, source.reason, source.stopped]).toEqual([false, why, why]);
    expect(shell.calls.map(([command]) => command)).toEqual(["voice_start", "voice_stop"]);
    voice.update(promptMicOff);
    voice.update(prompt);
    expect(shell.calls.map(([command]) => command)).toEqual(["voice_start", "voice_stop"]);
  });

  it("after a passing stop, keeps the mic, says why, and tries again only when asked", async () => {
    const shell = new FakeShell();
    const source = new NativeSpeechSource(shell, { available: true, reason: null }, "en-US");
    const ended: string[] = [];
    const voice = new VoiceLink(source, { heard: () => {}, submit: () => {}, ended: (why) => ended.push(why) });
    const commands = (): string[] => shell.calls.map(([command]) => command);
    voice.update(prompt);
    const why = "No microphone was found. Turn the mic off and on, or reopen the bar, to try again. You can type instead.";
    shell.emit("voice-ended", { reason: why, kind: "passing" });
    expect(ended).toEqual([why]);
    expect([source.available, source.reason, source.stopped]).toEqual([true, null, why]);
    // Redrawing the same prompt does not start again by itself.
    voice.update(prompt);
    expect(commands()).toEqual(["voice_start", "voice_stop"]);
    // Turning the mic off and on asks the app again, which checks the microphone afresh.
    voice.update(promptMicOff);
    voice.update(prompt);
    expect(commands()).toEqual(["voice_start", "voice_stop", "voice_start"]);
    expect(source.stopped).toBeNull();
    const heard: string[] = [];
    source.start((text) => heard.push(text));
    shell.emit("voice-text", { text: "open notes", final: true });
    expect(heard).toEqual(["open notes"]);
  });

  it("takes a stop without a known kind as lasting", async () => {
    const shell = new FakeShell();
    const source = new NativeSpeechSource(shell, { available: true, reason: null }, "en-US");
    source.start(() => {});
    shell.emit("voice-ended", { reason: "Something else." });
    expect([source.available, source.reason]).toEqual([false, "Something else."]);
  });

  it("finishes a spoken sentence into the task entry through VoiceLink", async () => {
    const shell = new FakeShell();
    const { voice, submitted } = link(new NativeSpeechSource(shell, { available: true, reason: null }, "en-US") as never);
    voice.update(prompt);
    shell.emit("voice-text", { text: "open notes", final: true });
    expect(submitted).toEqual(["open notes"]);
  });
});

describe("speechSourceFor", () => {
  it("uses the app's own listener on macOS and says why it is off", async () => {
    const { speechSourceFor, NativeSpeechSource } = await import("../src/ui/voice");
    const shell = new FakeShell();
    shell.status = { available: false, reason: "Speech recognition for xx does not run on this Mac." };
    const source = await speechSourceFor("mac", shell, "xx");
    expect(source).toBeInstanceOf(NativeSpeechSource);
    expect(source.available).toBe(false);
    expect(source.reason).toBe("Speech recognition for xx does not run on this Mac.");
    expect(shell.calls).toEqual([["voice_status", { locale: "xx" }]]);
  });

  it("keeps the webview's recognition on Windows and Linux", async () => {
    const { speechSourceFor, WebSpeechSource } = await import("../src/ui/voice");
    const shell = new FakeShell();
    expect(await speechSourceFor("windows", shell, "en-US")).toBeInstanceOf(WebSpeechSource);
    expect(await speechSourceFor("linux", shell, "en-US")).toBeInstanceOf(WebSpeechSource);
    expect(shell.calls).toEqual([]);
  });
});
