import { describe, expect, it } from "vitest";
import { adoptedRequest, canAllow, chosenIn, guideAnswer, initialState, partsToSee, preferencesIn, reduce, takesSteering, type OverlayInput, type OverlayState, type Sharing } from "../src/core/overlayState";

const run = (inputs: OverlayInput[], from: OverlayState = initialState({ micOn: true })): OverlayState =>
  inputs.reduce(reduce, from);

const submitted = (mode: "act" | "dry" | "guide" = "act"): OverlayState =>
  run([
    { type: "ui/open" },
    { type: "ui/setMode", mode },
    { type: "ui/submit", task: "t1", text: "Export this report", at: 1_000 },
  ]);

describe("the model a task uses", () => {
  it("is unknown until the bridge says, then kept for the task and forgotten once it is over", () => {
    expect(submitted().taskModel).toBeNull();
    const said = reduce(submitted(), { type: "task_model", task: "t1", model: "qwen3.8-omni-flash-realtime", brain: true });
    expect(said.taskModel).toEqual({ model: "qwen3.8-omni-flash-realtime", brain: true });
    expect(reduce(said, { type: "stopped", task: "t1" }).taskModel).toBeNull();
  });

  it("ignores another task's model", () => {
    const other = reduce(submitted(), { type: "task_model", task: "t9", model: "x/y", brain: false });
    expect(other.taskModel).toBeNull();
  });
});

describe("opening and closing the bar", () => {
  it("starts idle with typing, no voice approvals and Act mode", () => {
    expect(initialState()).toMatchObject({ phase: "idle", micOn: false, voiceApprovals: false, mode: "act", task: null });
  });

  it("opens the prompt from idle", () => {
    expect(run([{ type: "ui/open" }]).phase).toBe("prompt");
  });

  it("closes the prompt back to idle", () => {
    expect(run([{ type: "ui/open" }, { type: "ui/close" }]).phase).toBe("idle");
  });

  it("does not close a running task when the bar is toggled", () => {
    expect(reduce(submitted(), { type: "ui/close" }).phase).toBe("thinking");
  });

  it("toggles the mic", () => {
    expect(run([{ type: "ui/toggleMic" }]).micOn).toBe(false);
  });

  it("shows words as they are heard while the prompt is open", () => {
    const state = run([{ type: "ui/open" }, { type: "heard", task: "", text: "export this", final: false }]);
    expect(state.draft).toBe("export this");
  });

  it("ignores heard words while the mic is off", () => {
    const state = run([
      { type: "ui/open" },
      { type: "ui/toggleMic" },
      { type: "heard", task: "", text: "export this", final: false },
    ]);
    expect(state.draft).toBe("");
  });
});

describe("running a task", () => {
  it("goes to thinking on submit and remembers the task", () => {
    expect(submitted()).toMatchObject({ phase: "thinking", task: "t1", request: "Export this report", startedAt: 1_000 });
  });

  it("ignores an empty submission", () => {
    const state = run([{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "   ", at: 0 }]);
    expect(state.phase).toBe("prompt");
  });

  it("shows each step while working", () => {
    const state = reduce(submitted(), { type: "step", task: "t1", n: 2, title: "Clicking Export", dry: false });
    expect(state).toMatchObject({ phase: "working", step: { n: 2, title: "Clicking Export", dry: false } });
  });

  it("keeps the list of steps in order", () => {
    const state = run(
      [
        { type: "step", task: "t1", n: 1, title: "Reading the window", dry: false },
        { type: "step", task: "t1", n: 2, title: "Clicking Export", dry: false },
      ],
      submitted(),
    );
    expect(state.steps.map((s) => s.title)).toEqual(["Reading the window", "Clicking Export"]);
  });

  it("returns to thinking between steps", () => {
    const state = run(
      [
        { type: "step", task: "t1", n: 1, title: "Clicking Export", dry: false },
        { type: "thinking", task: "t1" },
      ],
      submitted(),
    );
    expect(state.phase).toBe("thinking");
  });

  it("updates elapsed time on a tick while a task runs", () => {
    expect(reduce(submitted(), { type: "ui/tick", at: 8_000 }).elapsedMs).toBe(7_000);
  });

  it("does not count time while idle", () => {
    expect(run([{ type: "ui/tick", at: 8_000 }]).elapsedMs).toBe(0);
  });

  it("finishes with the summary", () => {
    const state = reduce(submitted(), { type: "done", task: "t1", summary: "Saved Q3-revenue.pdf to Desktop", steps: 4 });
    expect(state).toMatchObject({ phase: "done", message: "Saved Q3-revenue.pdf to Desktop" });
  });

  it("reports a failure with its reason and detail", () => {
    const state = reduce(submitted(), {
      type: "failed",
      task: "t1",
      reason: "Couldn't find Export in Ledger",
      detail: "nothing changed",
    });
    expect(state).toMatchObject({ phase: "failed", message: "Couldn't find Export in Ledger", detail: "nothing changed" });
  });
});

describe("pause, confirm and undo", () => {
  const working = (): OverlayState =>
    reduce(submitted(), { type: "step", task: "t1", n: 1, title: "Clicking Export", dry: false });

  it("pauses with the reason", () => {
    const state = reduce(working(), { type: "paused", task: "t1", reason: "You are using the window the agent needs", resumable: true });
    expect(state).toMatchObject({ phase: "paused", message: "You are using the window the agent needs" });
  });

  it("remembers whether the pause can be ended from the bar", () => {
    const ours = reduce(working(), { type: "paused", task: "t1", reason: "Paused", resumable: true });
    const agents = reduce(working(), { type: "paused", task: "t1", reason: "Waiting", resumable: false });
    expect(ours.resumable).toBe(true);
    expect(agents.resumable).toBe(false);
  });

  it("keeps the hold on screen while the call under way finishes, then resumes to where the agent got", () => {
    const held = run(
      [
        { type: "paused", task: "t1", reason: "Holding…", resumable: true },
        { type: "thinking", task: "t1" },
        { type: "step", task: "t1", n: 2, title: "Typing 56", dry: false },
      ],
      working(),
    );
    expect(held).toMatchObject({ phase: "paused", message: "Holding…", resumeTo: "working", step: { n: 2 } });
    expect(reduce(held, { type: "resumed", task: "t1" }).phase).toBe("working");
    const thinking = run([{ type: "paused", task: "t1", reason: "Holding…", resumable: true }, { type: "thinking", task: "t1" }], working());
    expect(thinking).toMatchObject({ phase: "paused", resumeTo: "thinking" });
  });

  it("resumes to the phase it was in", () => {
    const state = run(
      [
        { type: "paused", task: "t1", reason: "r", resumable: true },
        { type: "resumed", task: "t1" },
      ],
      working(),
    );
    expect(state.phase).toBe("working");
  });

  it("asks before a risky action", () => {
    const state = reduce(working(), { type: "confirm", task: "t1", id: "c1", question: "Send this reply to Mara?", allow: "Send" });
    expect(state).toMatchObject({ phase: "confirm", confirm: { id: "c1", question: "Send this reply to Mara?", allow: "Send" } });
  });

  it("shows the model's words for the step after the question", () => {
    const called = "The model calls this step “Open the File menu”.";
    const state = reduce(working(), { type: "confirm", task: "t1", id: "c1", question: "Allow this click?", allow: "Allow", called });
    expect(state.confirm?.question).toBe(`Allow this click? ${called}`);
  });

  it("goes back to thinking once the question is answered", () => {
    const asked = reduce(working(), { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" });
    const state = reduce(asked, { type: "ui/answer", allow: true });
    expect(state).toMatchObject({ phase: "thinking", confirm: null });
  });

  it("says what was undone", () => {
    const state = reduce(working(), { type: "undone", task: "t1", summary: "Moved 3 files back to Downloads" });
    expect(state).toMatchObject({ phase: "undone", message: "Moved 3 files back to Downloads" });
  });
});

describe("a question's picture", () => {
  const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
  const working = (): OverlayState =>
    reduce(submitted(), { type: "step", task: "t1", n: 1, title: "Watching the window", dry: false });
  const ask = (preview?: unknown): OverlayInput =>
    ({ type: "confirm", task: "t1", id: "c1", question: "Allow clicks in this area?", allow: "Allow", preview }) as OverlayInput;
  const asked = (): OverlayState => reduce(working(), ask(PNG));
  const SEE_ALL: OverlayInput[] = [
    { type: "ui/partSeen", id: "c1", part: "picture" },
    { type: "ui/partSeen", id: "c1", part: "question" },
  ];
  const seeAll = (state: OverlayState): OverlayState => run(SEE_ALL, state);

  it("is kept with the open question", () => {
    expect(asked()).toMatchObject({
      phase: "confirm",
      confirm: { id: "c1", question: "Allow clicks in this area?", allow: "Allow", preview: PNG },
    });
  });

  it("is none when the question comes without one", () => {
    expect(reduce(working(), ask()).confirm).toMatchObject({ question: "Allow clicks in this area?", preview: null });
  });

  it.each([
    ["a wrong prefix", "data:image/gif;base64,R0lGODlhAQABAAAAACw="],
    ["a javascript: URL", "javascript:alert(1)"],
    ["a remote URL", "https://example.com/a.png"],
    ["an SVG", "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="],
    ["characters that are not base64", "data:image/png;base64,iVBOR<script>"],
    ["one over the length limit", `data:image/png;base64,${"A".repeat(98_304)}`],
    ["a number", 7],
    ["the parser's mark for one that may not be shown", ""],
    ["null", null],
  ])("drops %s, and asks without any way to allow", (_name, preview) => {
    const state = reduce(working(), ask(preview));
    expect(state).toMatchObject({
      phase: "confirm",
      view: "panel",
      confirm: { question: "Allow clicks in this area?", allow: "Allow", preview: null, picture: "missing" },
    });
    expect(canAllow(state)).toBe(false);
    expect(reduce(state, { type: "ui/answer", allow: true })).toBe(state);
    expect(reduce(state, { type: "ui/answer", allow: false })).toMatchObject({ phase: "thinking", confirm: null });
  });

  it("waits for the panel to show the picture before it can be allowed", () => {
    const state = asked();
    expect(state.confirm?.picture).toBe("pending");
    expect(canAllow(state)).toBe(false);
    expect(reduce(state, { type: "ui/answer", allow: true })).toBe(state);
    const shown = reduce(state, { type: "ui/pictureShown", id: "c1" });
    expect(shown.confirm?.picture).toBe("shown");
    expect(canAllow(shown)).toBe(false);
    const reviewed = seeAll(shown);
    expect(canAllow(reviewed)).toBe(true);
    expect(reduce(reviewed, { type: "ui/answer", allow: true })).toMatchObject({ phase: "thinking", confirm: null });
  });

  it("waits until the picture, the question with its limits and the window's text have each been in view", () => {
    const withText = reduce(working(), { ...(ask(PNG) as object), screen_text: ["Row 3"] } as OverlayInput);
    let state = reduce(withText, { type: "ui/pictureShown", id: "c1" });
    for (const part of ["picture", "question"] as const) {
      state = reduce(state, { type: "ui/partSeen", id: "c1", part });
      expect(canAllow(state)).toBe(false);
    }
    state = reduce(state, { type: "ui/partSeen", id: "c1", part: "screenText" });
    expect(state.confirm?.seen).toEqual(["picture", "question", "screenText"]);
    expect(canAllow(state)).toBe(true);
    // Without text in the area there is no text to see.
    expect(partsToSee(asked().confirm as NonNullable<OverlayState["confirm"]>)).toEqual(["picture", "question"]);
  });

  it("counts a part as seen only for the open question, in the panel, once its picture is drawn", () => {
    const pending = asked();
    expect(reduce(pending, { type: "ui/partSeen", id: "c1", part: "picture" })).toBe(pending);
    const shown = reduce(pending, { type: "ui/pictureShown", id: "c1" });
    expect(reduce(shown, { type: "ui/partSeen", id: "c0", part: "picture" })).toBe(shown);
    const inPill = { ...shown, view: "pill" as const };
    for (const input of [{ type: "ui/partSeen", id: "c1", part: "picture" }, { type: "ui/pictureShown", id: "c1" }] as OverlayInput[]) {
      expect(reduce(inPill, input).confirm).toMatchObject({ picture: "pending", seen: [] });
    }
  });

  it.each<[string, OverlayInput]>([
    ["the panel is collapsed", { type: "ui/close" }],
    ["a pause interrupts the question", { type: "paused", task: "t1", reason: "You are using the mouse", resumable: true }],
  ])("goes back to pending, with nothing seen, when %s, and must be drawn and seen again", (_name, input) => {
    const reviewed = seeAll(reduce(asked(), { type: "ui/pictureShown", id: "c1" }));
    const dropped = reduce(reviewed, input);
    expect(dropped.confirm).toMatchObject({ picture: "pending", seen: [] });
    expect(canAllow(dropped)).toBe(false);
    const back = reduce(dropped, input.type === "ui/close" ? { type: "ui/open" } : { type: "resumed", task: "t1" });
    expect(back).toMatchObject({ phase: "confirm", view: "panel", confirm: { picture: "pending", seen: [] } });
    expect(canAllow(back)).toBe(false);
    expect(canAllow(seeAll(reduce(back, { type: "ui/pictureShown", id: "c1" })))).toBe(true);
  });

  it("stays missing when the panel is collapsed and opened again", () => {
    const failed = reduce(asked(), { type: "ui/pictureFailed", id: "c1" });
    const again = run([{ type: "ui/close" }, { type: "ui/open" }, { type: "ui/pictureShown", id: "c1" }], failed);
    expect(again.confirm?.picture).toBe("missing");
  });

  it.each<[string, Record<string, unknown>]>([
    ["screen text of 9 lines", { screen_text: Array.from({ length: 9 }, () => "a") }],
    ["a screen text line of 81 characters", { screen_text: ["x".repeat(81)] }],
    ["screen text that is not a list", { screen_text: "Row 3" }],
    ["a target of 201 characters", { target: "y".repeat(201) }],
  ])("treats %s as a picture that cannot be shown, never as no text", (_name, extra) => {
    for (const preview of [PNG, undefined]) {
      const state = reduce(working(), { ...(ask(preview) as object), ...extra } as OverlayInput);
      expect(state.confirm).toMatchObject({ picture: "missing", preview: null });
      expect(canAllow(state)).toBe(false);
      expect(reduce(state, { type: "ui/pictureShown", id: "c1" }).confirm?.picture).toBe("missing");
    }
  });

  it.each<[string, OverlayInput[]]>([
    ["it is allowed", [{ type: "ui/pictureShown", id: "c1" }, ...SEE_ALL, { type: "ui/answer", allow: true }]],
    ["it is skipped", [{ type: "ui/answer", allow: false }]],
    ["the agent moves on without an answer", [{ type: "thinking", task: "t1" }]],
    ["the task fails", [{ type: "failed", task: "t1", reason: "The window closed", detail: "" }]],
  ])("goes back to the pill the person had once %s", (_name, inputs) => {
    expect(asked().view).toBe("panel");
    expect(run(inputs, asked()).view).toBe("pill");
  });

  it("stays in the panel after it is answered when the panel was open before, or the person chose it since", () => {
    const opened = reduce(working(), { type: "ui/open" });
    expect(reduce(reduce(opened, ask(PNG)), { type: "ui/answer", allow: false }).view).toBe("panel");
    const chosen = run([{ type: "ui/close" }, { type: "ui/open" }, { type: "ui/answer", allow: false }], asked());
    expect(chosen.view).toBe("panel");
    const collapsed = run([{ type: "ui/close" }, { type: "ui/answer", allow: false }], asked());
    expect(collapsed.view).toBe("pill");
  });

  it("goes back to the pill after a second question that follows the first in the panel", () => {
    const second = { ...(ask(PNG) as object), id: "c2" } as OverlayInput;
    expect(run([second, { type: "ui/answer", allow: false }], asked()).view).toBe("pill");
  });

  it("cannot be allowed once its picture failed, even if a late load says shown", () => {
    const failed = reduce(asked(), { type: "ui/pictureFailed", id: "c1" });
    expect(failed.confirm?.picture).toBe("missing");
    expect(canAllow(failed)).toBe(false);
    expect(reduce(failed, { type: "ui/pictureShown", id: "c1" })).toBe(failed);
    // A picture that was shown and then fails is missing too.
    const shown = reduce(asked(), { type: "ui/pictureShown", id: "c1" });
    expect(reduce(shown, { type: "ui/pictureFailed", id: "c1" }).confirm?.picture).toBe("missing");
  });

  it("takes word of a picture only for the question that is open", () => {
    const state = asked();
    expect(reduce(state, { type: "ui/pictureShown", id: "c0" })).toBe(state);
    const plain = reduce(working(), ask());
    expect(reduce(plain, { type: "ui/pictureFailed", id: "c1" })).toBe(plain);
  });

  it("opens the panel for a question with a picture, and leaves the view alone for one without", () => {
    expect(working().view).toBe("pill");
    expect(asked().view).toBe("panel");
    expect(reduce(working(), ask()).view).toBe("pill");
    expect(canAllow(reduce(working(), ask()))).toBe(true);
  });

  it("keeps the screen text and the target only when they keep to their limits", () => {
    const withParts = (screen_text: unknown, target: unknown): OverlayInput =>
      ({ ...(ask(PNG) as object), screen_text, target }) as OverlayInput;
    expect(reduce(working(), withParts(["Row 3", "Paid"], "the lit cell")).confirm).toMatchObject({
      screenText: ["Row 3", "Paid"],
      target: "the lit cell",
    });
    expect(reduce(working(), withParts(["x".repeat(81)], "y".repeat(201))).confirm).toMatchObject({
      screenText: [],
      target: null,
    });
  });

  it.each<[string, OverlayInput]>([
    ["the question is answered", { type: "ui/answer", allow: false }],
    ["the task is stopped from the bar", { type: "ui/stop" }],
    ["the task is stopped", { type: "stopped", task: "t1" }],
    ["the task is done", { type: "done", task: "t1", summary: "Clicked it", steps: 2 }],
    ["the task fails", { type: "failed", task: "t1", reason: "The window closed", detail: "" }],
    ["the agent moves on without an answer", { type: "thinking", task: "t1" }],
    ["a step comes", { type: "step", task: "t1", n: 2, title: "Clicking", dry: false }],
    ["an undo comes", { type: "undone", task: "t1", summary: "Undid it" }],
  ])("is let go when %s", (_name, input) => {
    const state = reduce(asked(), input);
    expect(state.confirm).toBeNull();
    expect(JSON.stringify(state)).not.toContain("base64");
  });

  it("stays while a pause interrupts the question, and the question comes back with it", () => {
    const paused = reduce(asked(), { type: "paused", task: "t1", reason: "You are using the mouse", resumable: true });
    expect(paused.confirm?.preview).toBe(PNG);
    const resumed = reduce(paused, { type: "resumed", task: "t1" });
    expect(resumed).toMatchObject({ phase: "confirm", confirm: { preview: PNG } });
  });

  it("is let go when the task moves on after a pause", () => {
    const paused = reduce(asked(), { type: "paused", task: "t1", reason: "You are using the mouse", resumable: true });
    const moved = run([{ type: "resumed", task: "t1" }, { type: "thinking", task: "t1" }], paused);
    expect(moved.confirm).toBeNull();
  });
});

describe("guide mode", () => {
  const mark = (n: number, title: string) =>
    ({ type: "guide", task: "t1", n, total: 2, title, shape: "circle", x: 1088, y: 295, w: 116, h: 56, label: `${n}` }) as const;
  const guided = (): OverlayState =>
    run([mark(1, "Click Export, top right"), mark(2, "Then choose PDF")], submitted("guide"));

  it("shows the first pointer and its position in the sequence", () => {
    expect(guided()).toMatchObject({ phase: "guiding", guide: { n: 1, total: 2, title: "Click Export, top right", x: 1088 } });
  });

  it("moves to the next pointer when asked", () => {
    expect(reduce(guided(), { type: "ui/guideNext" }).guide?.title).toBe("Then choose PDF");
  });

  it("keeps the pointers on screen when the agent has finished explaining", () => {
    const state = reduce(guided(), { type: "done", task: "t1", summary: "That's how you export", steps: 0 });
    expect(state).toMatchObject({ phase: "guiding", message: "That's how you export" });
  });

  it("waits for the next pointer when Next is pressed before it arrives", () => {
    const first = run([mark(1, "Click Export, top right")], submitted("guide"));
    expect(reduce(first, { type: "ui/guideNext" })).toMatchObject({ phase: "guiding", guide: { n: 1 } });
  });

  it("waits while the agent may still add steps of an unknown count", () => {
    const live = { ...mark(1, "Click Export"), total: 0 };
    const first = run([live], submitted("guide"));
    expect(reduce(first, { type: "ui/guideNext" }).phase).toBe("guiding");
  });

  it("finishes after the last pointer", () => {
    const state = run([{ type: "ui/guideNext" }, { type: "ui/guideNext" }], guided());
    expect(state).toMatchObject({ phase: "done", guide: null });
  });

  it("uses the agent's summary when it finishes", () => {
    const state = run(
      [{ type: "done", task: "t1", summary: "That's how you export", steps: 0 }, { type: "ui/guideNext" }, { type: "ui/guideNext" }],
      guided(),
    );
    expect(state.message).toBe("That's how you export");
  });

  it("says the guide is finished when the agent gave no summary", () => {
    expect(run([{ type: "ui/guideNext" }, { type: "ui/guideNext" }], guided()).message).toBe("Guide finished");
  });

  // The real agent keeps looking and thinking after it shows a spot; the spot must stay on screen.
  it("keeps showing the guide while the agent thinks and looks after it", () => {
    const state = run(
      [
        mark(1, "Click Export, top right"),
        { type: "thinking", task: "t1" },
        { type: "step", task: "t1", n: 2, title: "Check the spot", dry: false },
        { type: "done", task: "t1", summary: "That's how you export", steps: 2 },
      ],
      submitted("guide"),
    );
    expect(state).toMatchObject({ phase: "guiding", message: "That's how you export", guide: { title: "Click Export, top right" } });
  });

  it("still follows the agent's steps while a guide is shown", () => {
    const state = run(
      [mark(1, "Click Export, top right"), { type: "step", task: "t1", n: 2, title: "Check the spot", dry: false }],
      submitted("guide"),
    );
    expect(state.steps.map((step) => step.title)).toContain("Check the spot");
  });

  it("can still pause or ask while a guide is shown", () => {
    const paused = run([mark(1, "Click Export, top right"), { type: "paused", task: "t1", reason: "Paused", resumable: true }], submitted("guide"));
    expect(paused.phase).toBe("paused");
    expect(reduce(paused, { type: "resumed", task: "t1" }).phase).toBe("guiding");
  });
});

describe("a guide that follows along", () => {
  const listed = (n: number) =>
    ({ type: "guide", task: "t1", n, total: 3, title: `Step ${n}`, shape: "none", x: 0, y: 0, w: 0, h: 0, label: `Step ${n}` }) as const;
  const followed = (n: number) => ({ ...listed(n), next: `guide-${n}` }) as const;
  const found = (n: number, x: number) => ({ ...followed(n), shape: "box", x, y: 40, w: 60, h: 30 }) as const;
  const acted = (n: number) => ({ ...followed(n), acted: true }) as const;
  const list = (more: OverlayInput[] = []): OverlayState => run([listed(1), listed(2), listed(3), ...more], submitted("guide"));

  it("puts a place on the step it is for, and takes it away again, without adding a step", () => {
    const shown = list([followed(1), found(1, 300)]);
    expect(shown).toMatchObject({ phase: "guiding", guide: { n: 1, shape: "box", x: 300 } });
    expect(shown.guides).toHaveLength(3);
    expect(reduce(shown, followed(1))).toMatchObject({ guide: { n: 1, shape: "none" } });
  });

  it("goes on when the person did the step, and ends after the last one", () => {
    const second = list([found(1, 300), acted(1)]);
    expect(second).toMatchObject({ phase: "guiding", guideIndex: 1, guide: { n: 2, shape: "none" } });
    const ended = run([acted(2), acted(3)], second);
    expect(ended).toMatchObject({ phase: "done", guide: null, message: "Guide finished" });
    expect(reduce(ended, { type: "done", task: "t1", summary: "Late", steps: 1 })).toBe(ended);
  });

  it("never goes back to a step the person has left", () => {
    const left = list([followed(1), { type: "ui/guideNext" }]);
    for (const late of [found(1, 300), followed(1), acted(1)]) {
      expect(reduce(left, late)).toMatchObject({ phase: "guiding", guideIndex: 1, guide: { n: 2 } });
    }
  });

  it("does not leave a pause when an old place goes", () => {
    const paused = list([found(1, 300), { type: "paused", task: "t1", reason: "Holding…", resumable: true }, followed(1)]);
    expect(paused.phase).toBe("paused");
    expect(reduce(paused, { type: "resumed", task: "t1" })).toMatchObject({ phase: "guiding", guide: { n: 1, shape: "none" } });
  });

  it("comes back to the list after its question, whatever the answer", () => {
    const asked = list([{ type: "confirm", task: "t1", id: "c1", question: "Follow along?", allow: "Allow" }]);
    const answered = run([{ type: "ui/answer", allow: false }, followed(1)], asked);
    expect(answered).toMatchObject({ phase: "guiding", guide: { n: 1, title: "Step 1" } });
    expect(reduce(answered, { type: "done", task: "t1", summary: "Suggestions only.", steps: 1 })).toMatchObject({ phase: "guiding", message: "Suggestions only." });
  });

  describe("one step at a time", () => {
    const shown = (n: number) => ({ ...listed(n), total: 0 }) as const;
    const circled = (n: number) => ({ ...shown(n), next: `guide-${n}`, shape: "circle", x: 300, y: 40, w: 72, h: 72 }) as const;
    const did = (n: number) => ({ ...shown(n), next: `guide-${n}`, acted: true }) as const;
    const first = (more: OverlayInput[] = []): OverlayState => run([shown(1), circled(1), ...more], submitted("guide"));

    it("keeps a step the person did until the agent names the next one", () => {
      expect(first()).toMatchObject({ phase: "guiding", guide: { n: 1, shape: "circle" } });
      const looking = first([did(1), { type: "step", task: "t1", n: 2, title: "Notes", dry: false }, { type: "thinking", task: "t1" }]);
      expect(looking).toMatchObject({ phase: "guiding", guide: { n: 1, shape: "none" } });
      const second = run([shown(2), circled(2)], looking);
      expect(second).toMatchObject({ phase: "guiding", guideIndex: 1, guide: { n: 2, shape: "circle", next: "guide-2" } });
      expect(second.guides).toHaveLength(2);
    });

    it("waits for the agent after Next, and answers for the step", () => {
      expect(guideAnswer(first())).toBe("guide-1");
      expect(reduce(first(), { type: "ui/guideNext" })).toMatchObject({ phase: "guiding", guide: { n: 1 } });
    });

    it("ends at once with the agent's words after the last step, and not under a step still to do", () => {
      const done = { type: "done", task: "t1", summary: "It is exported", steps: 2 } as const;
      expect(first([did(1), done])).toMatchObject({ phase: "done", message: "It is exported" });
      expect(first([done])).toMatchObject({ phase: "guiding", message: "It is exported", guide: { n: 1 } });
    });

    it("asks again between two steps", () => {
      const asked = first([did(1), { type: "confirm", task: "t1", id: "c1", question: "Look again?", allow: "Allow" }]);
      expect(asked.phase).toBe("confirm");
      const next = run([{ type: "ui/answer", allow: true }, shown(2), circled(2)], asked);
      expect(next).toMatchObject({ phase: "guiding", guide: { n: 2, shape: "circle" } });
    });

    it("goes on counting after a change of the task", () => {
      const changed = first([{ type: "ui/steer", text: "As PDF" }, { type: "steer", task: "t1", state: "taken" }]);
      expect(changed).toMatchObject({ phase: "thinking", guide: null });
      const next = run([shown(2), circled(2)], changed);
      expect(next).toMatchObject({ phase: "guiding", guide: { n: 2, shape: "circle" } });
      expect(next.guides).toHaveLength(1);
      expect(run([did(2), shown(3)], next)).toMatchObject({ guide: { n: 3 } });
    });
  });

  it("answers for a step only while the agent follows along", () => {
    expect(guideAnswer(list())).toBeNull();
    expect(guideAnswer(list([followed(1)]))).toBe("guide-1");
    expect(guideAnswer(list([followed(1), { type: "done", task: "t1", summary: "Done", steps: 1 }]))).toBeNull();
    expect(guideAnswer(list([followed(1), { type: "paused", task: "t1", reason: "Paused", resumable: true }]))).toBeNull();
  });
});

describe("stopping", () => {
  it("says it stopped, forgets the task, and goes idle once it settles", () => {
    const stopped = reduce(submitted(), { type: "ui/stop" });
    expect(stopped).toMatchObject({ phase: "stopped", message: "Stopped", fresh: true, task: null, view: "pill", focused: false });
    expect(reduce(stopped, { type: "ui/settle" })).toMatchObject({ phase: "idle", task: null });
    expect(reduce(stopped, { type: "ui/dismiss" }).phase).toBe("idle");
  });

  it("closes at once when there is nothing running to stop", () => {
    const done = reduce(submitted(), { type: "done", task: "t1", summary: "ok", steps: 1 });
    expect(reduce(done, { type: "ui/stop" }).phase).toBe("idle");
  });

  it("follows up a stopped task opened from its notice, as a new task that the old one cannot reach", () => {
    const opened = reduce(reduce(submitted(), { type: "ui/stop" }), { type: "ui/open" });
    const turns = [{ request: "Export this report", summary: "Stopped" }];
    expect(opened).toMatchObject({ phase: "prompt", view: "panel", focused: true, task: null, request: "", turns });
    const next = reduce(opened, { type: "ui/submit", task: "t2", text: "Try the File menu", at: 1 });
    expect(next).toMatchObject({ phase: "thinking", task: "t2", request: "Try the File menu", followUp: true, turns });
    expect(reduce(next, { type: "stopped", task: "t1" })).toBe(next);
  });

  it("forgets a stopped task once its notice goes, is dismissed, or its prompt is closed", () => {
    const stopped = reduce(submitted(), { type: "ui/stop" });
    for (const end of [[{ type: "ui/settle" }], [{ type: "ui/dismiss" }], [{ type: "ui/open" }, { type: "ui/close" }]] as OverlayInput[][]) {
      const state = run([...end, { type: "ui/open" }, { type: "ui/submit", task: "t2", text: "Sort it", at: 1 }], stopped);
      expect(state).toMatchObject({ task: "t2", followUp: false, turns: [] });
    }
  });

  it("ignores late events from a stopped task", () => {
    const stopped = reduce(submitted(), { type: "ui/stop" });
    const state = reduce(stopped, { type: "step", task: "t1", n: 3, title: "Saving", dry: false });
    expect(state.phase).toBe("stopped");
  });

  it("ignores events from a different task", () => {
    const state = reduce(submitted(), { type: "done", task: "old", summary: "stale", steps: 1 });
    expect(state.phase).toBe("thinking");
  });

  it("says so when the agent reports the task stopped", () => {
    expect(reduce(submitted(), { type: "stopped", task: "t1" })).toMatchObject({ phase: "stopped", fresh: true });
  });

  it("shows a finished or failed task fresh until it settles, then keeps it", () => {
    const done = reduce(submitted(), { type: "done", task: "t1", summary: "Sent the report", steps: 1 });
    expect(done).toMatchObject({ phase: "done", fresh: true });
    expect(reduce(done, { type: "ui/settle" })).toMatchObject({ phase: "done", fresh: false, message: "Sent the report" });
    const failed = reduce(submitted(), { type: "failed", task: "t1", reason: "No network", detail: "" });
    expect(reduce(failed, { type: "ui/settle" })).toMatchObject({ phase: "failed", fresh: false, message: "No network" });
    expect(reduce(submitted(), { type: "ui/settle" }).phase).toBe("thinking");
  });

  it("dismisses a finished task back to idle", () => {
    const done = reduce(submitted(), { type: "done", task: "t1", summary: "ok", steps: 1 });
    expect(reduce(done, { type: "ui/dismiss" })).toMatchObject({ phase: "idle", task: null });
  });
});

describe("following up", () => {
  it("keeps the same task when a follow-up is sent after done", () => {
    const done = reduce(submitted(), { type: "done", task: "t1", summary: "ok", steps: 1 });
    const state = run(
      [{ type: "ui/open" }, { type: "ui/submit", task: "t2", text: "Now email it", at: 9_000 }],
      done,
    );
    expect(state).toMatchObject({ phase: "thinking", task: "t1", request: "Now email it", followUp: true });
  });

  it("starts a fresh task after a dismissal", () => {
    const done = reduce(submitted(), { type: "done", task: "t1", summary: "ok", steps: 1 });
    const state = run(
      [{ type: "ui/dismiss" }, { type: "ui/open" }, { type: "ui/submit", task: "t2", text: "Sort it", at: 9_000 }],
      done,
    );
    expect(state).toMatchObject({ task: "t2", followUp: false });
  });
});

describe("modes", () => {
  it("changes mode while the prompt is open", () => {
    expect(run([{ type: "ui/open" }, { type: "ui/setMode", mode: "dry" }]).mode).toBe("dry");
  });

  it("does not change mode while a task runs", () => {
    expect(reduce(submitted("act"), { type: "ui/setMode", mode: "guide" }).mode).toBe("act");
  });
});

describe("two views: the pill and the panel", () => {
  const done = (): OverlayState => reduce(submitted(), { type: "done", task: "t1", summary: "Saved it", steps: 1 });

  it("opens the prompt in the panel, holding the keyboard", () => {
    expect(run([{ type: "ui/open" }])).toMatchObject({ phase: "prompt", view: "panel", focused: true });
  });

  it("goes back to the pill once a task is sent, and lets go of the keyboard", () => {
    expect(submitted()).toMatchObject({ view: "pill", focused: false });
  });

  it("goes to the panel instead when that is the chosen view", () => {
    const state = run([{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "x", at: 0 }], initialState({ defaultView: "panel" }));
    expect(state).toMatchObject({ view: "panel", focused: false });
  });

  it("expands a running task into the panel and takes the keyboard when opened", () => {
    expect(reduce(submitted(), { type: "ui/open" })).toMatchObject({ phase: "thinking", view: "panel", focused: true });
  });


  it("collapses the panel back to the pill on close, keeping the task", () => {
    const panel = reduce(submitted(), { type: "ui/open" });
    expect(reduce(panel, { type: "ui/close" })).toMatchObject({ phase: "thinking", task: "t1", view: "pill", focused: false });
  });

  it("keeps the answer on screen when a finished task is opened to follow up", () => {
    expect(reduce(done(), { type: "ui/open" })).toMatchObject({ phase: "done", message: "Saved it", view: "panel", focused: true });
  });

  it("takes a follow-up typed under the answer", () => {
    const state = run([{ type: "ui/open" }, { type: "ui/submit", task: "t2", text: "Now email it", at: 9_000 }], done());
    expect(state).toMatchObject({ phase: "thinking", task: "t1", request: "Now email it", followUp: true });
  });

  it("keeps the earlier turns of the conversation", () => {
    const state = run([{ type: "ui/open" }, { type: "ui/submit", task: "t2", text: "Now email it", at: 9_000 }], done());
    expect(state.turns).toEqual([{ task: "t1", request: "Export this report", summary: "Saved it" }]);
  });

  it("takes a follow-up after a failure too", () => {
    const failed = reduce(submitted(), { type: "failed", task: "t1", reason: "No Export button", detail: "" });
    const state = run([{ type: "ui/open" }, { type: "ui/submit", task: "t2", text: "Use the File menu", at: 1 }], failed);
    expect(state).toMatchObject({ phase: "thinking", task: "t1", followUp: true });
  });

  it("does not take a new request while a task runs", () => {
    const panel = reduce(submitted(), { type: "ui/open" });
    expect(reduce(panel, { type: "ui/submit", task: "t2", text: "Something else", at: 1 })).toBe(panel);
  });

  it("forgets the turns when a fresh task starts", () => {
    const followed = run([{ type: "ui/open" }, { type: "ui/submit", task: "t2", text: "Now email it", at: 9_000 }], done());
    const fresh = run([{ type: "ui/dismiss" }, { type: "ui/open" }, { type: "ui/submit", task: "t3", text: "Sort it", at: 1 }], followed);
    expect(fresh.turns).toEqual([]);
  });

  it("changes the chosen view from settings", () => {
    const chosen = { defaultView: "panel", sharing: { kind: "all" } } as const;
    expect(reduce(initialState(), { type: "ui/setPreferences", chosen }).defaultView).toBe("panel");
  });
});

describe("preferences from settings", () => {
  it("can start with the mic off", () => {
    expect(initialState({ micOn: false }).micOn).toBe(false);
  });
});

describe("private mode", () => {
  const mail: Sharing = { kind: "app", app: "Mail" };
  const submit = (state: OverlayState): OverlayState =>
    reduce(reduce(state, { type: "ui/open" }), { type: "ui/submit", task: "t1", text: "Reply to Dana", at: 0 });

  it("starts a task in the shared app and remembers which app that task shares", () => {
    const running = submit(initialState({ sharing: mail }));
    expect(running).toMatchObject({ phase: "thinking", task: "t1", shared: "Mail" });
  });

  it("does not start a task until an app is picked, and says how to pick one", () => {
    const blocked = submit(initialState({ sharing: { kind: "unpicked" } }));
    expect(blocked).toMatchObject({ phase: "failed", task: null, request: "Reply to Dana", shared: null });
    expect(blocked.message).toBe("Pick the app to share");
  });

  it("keeps the app a task shares when the setting changes while it runs", () => {
    const chosen = { defaultView: "pill", sharing: { kind: "all" } } as const;
    const running = reduce(submit(initialState({ sharing: mail })), { type: "ui/setPreferences", chosen });
    expect(running.shared).toBe("Mail");
    const next = submit(reduce(running, { type: "ui/stop" }));
    expect(next.shared).toBeNull();
  });

  it("starts from the stored settings, or from its own defaults when there are none", () => {
    const stored = { micOn: false, defaultView: "panel", privateMode: true, privateApp: "Mail" } as const;
    expect(preferencesIn(stored)).toEqual({ micOn: false, mode: "act", defaultView: "panel", sharing: mail, voiceApprovals: false, voicePictures: {} });
    expect(preferencesIn(null)).toEqual({});
  });

  it("starts in the mode the person last picked", () => {
    const stored = { micOn: true, defaultView: "pill", privateMode: false, privateApp: null, mode: "dry" } as const;
    expect(initialState(preferencesIn(stored)).mode).toBe("dry");
  });

  it("reads the setting: off shares every app, on with no pick shares none yet", () => {
    const sharing = (privateMode: boolean, privateApp: string | null) =>
      chosenIn({ defaultView: "panel", privateMode, privateApp }).sharing;
    expect(sharing(false, "Mail")).toEqual({ kind: "all" });
    expect(sharing(true, null)).toEqual({ kind: "unpicked" });
    expect(sharing(true, "")).toEqual({ kind: "unpicked" });
    expect(sharing(true, "Mail")).toEqual(mail);
    expect(chosenIn({ defaultView: "panel", privateMode: true, privateApp: "Mail" }).defaultView).toBe("panel");
  });
});

describe("an area agreement, while the bar lets clicks through", () => {
  const busy: OverlayInput = { type: "hands", task: "t1", state: "busy", agreement: "a1", until_ms: 0 };
  const free: OverlayInput = { type: "hands", task: "t1", state: "free", agreement: "a1" };
  const working = (): OverlayState =>
    run([{ type: "step", task: "t1", n: 1, title: "Clicking", dry: false }, { type: "ui/open" }], submitted());

  it("collapses to the pill, lets go of the keyboard and marks the agreement", () => {
    const state = reduce(working(), busy);
    expect(state).toMatchObject({ hands: "a1", view: "pill", focused: false, phase: "working" });
  });

  it("does not open over the area while it holds", () => {
    const state = run([busy, { type: "ui/open" }], working());
    expect(state.view).toBe("pill");
  });

  it("ends on free for the same agreement only", () => {
    const state = run([busy, { ...free, agreement: "a2" }], working());
    expect(state.hands).toBe("a1");
    expect(reduce(state, free).hands).toBeNull();
  });

  it("ignores busy for another task or once the task is over", () => {
    expect(reduce(working(), { ...busy, task: "t2" }).hands).toBeNull();
    expect(reduce(initialState(), busy).hands).toBeNull();
  });

  it("never holds over a question", () => {
    const asked = reduce(working(), { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" });
    expect(reduce(asked, busy)).toBe(asked);
  });

  it("clears before a question is shown, so its buttons can be clicked", () => {
    const state = run([busy, { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" }], working());
    expect(state).toMatchObject({ hands: null, phase: "confirm" });
  });

  it.each<OverlayInput>([
    { type: "failed", task: "t1", reason: "r", detail: "d" },
    { type: "done", task: "t1", summary: "s", steps: 1 },
    { type: "stopped", task: "t1" },
    { type: "paused", task: "t1", reason: "You moved the mouse", resumable: true },
  ])("clears on $type", (event) => {
    expect(run([busy, event], working()).hands).toBeNull();
  });

  it("clears when the person stops or starts again", () => {
    expect(run([busy, { type: "ui/stop" }], working()).hands).toBeNull();
  });

  it("keeps the core's notice when the bar could not be made clickable again", () => {
    const state = run([busy, { ...free, notice: "Vayun could not be made clickable again" }], working());
    expect(state).toMatchObject({ hands: null, handsNotice: "Vayun could not be made clickable again" });
  });
});

describe("changing course while the task works", () => {
  const working = (): OverlayState =>
    reduce(submitted(), { type: "step", task: "t1", n: 1, title: "Typing 30", dry: false });
  const asked = (): OverlayState =>
    reduce(working(), { type: "confirm", task: "t1", id: "c1", question: "Send the reply?", allow: "Send" });

  it("takes new words while the task runs, without starting a new task", () => {
    const state = reduce(working(), { type: "ui/steer", text: "  Not 30, make it 20 " });
    expect(state).toMatchObject({ phase: "working", task: "t1", request: "Export this report" });
    expect(state.steering).toEqual({ text: "Not 30, make it 20", state: "sending", after: null });
  });

  it("takes none while the bar lets the agent's clicks through", () => {
    const busy = reduce(working(), { type: "hands", task: "t1", state: "busy", agreement: "a1" });
    expect(reduce(busy, { type: "ui/steer", text: "Not 30" })).toBe(busy);
  });

  it("takes none while no task runs, nor empty words", () => {
    const done = reduce(working(), { type: "done", task: "t1", summary: "ok", steps: 1 });
    expect(reduce(done, { type: "ui/steer", text: "Not 30" })).toBe(done);
    const state = working();
    expect(reduce(state, { type: "ui/steer", text: "  " })).toBe(state);
  });

  it("withdraws the open question once the agent takes the new words: it can no longer be allowed", () => {
    const state = run(
      [
        { type: "ui/steer", text: "Not 30, make it 20" },
        { type: "steer", task: "t1", state: "taken" },
      ],
      asked(),
    );
    expect(state).toMatchObject({ phase: "thinking", confirm: null, steering: { state: "taken" } });
    expect(canAllow(state)).toBe(false);
    expect(reduce(state, { type: "ui/answer", allow: true })).toBe(state);
  });

  it("keeps the question while the words are on their way, and when the agent cannot take them", () => {
    const sending = reduce(asked(), { type: "ui/steer", text: "Not 30" });
    expect(sending).toMatchObject({ phase: "confirm", confirm: { id: "c1" } });
    const refused = reduce(sending, { type: "steer", task: "t1", state: "not_taken" });
    expect(refused).toMatchObject({ phase: "confirm", confirm: { id: "c1" }, steering: { state: "not_taken" } });
    expect(refused.instructions).toEqual([]);
  });

  it("stays paused: new words do not resume, and a question paused on is withdrawn", () => {
    const paused = reduce(asked(), { type: "paused", task: "t1", reason: "Paused", resumable: true });
    const state = run(
      [
        { type: "ui/steer", text: "Not 30" },
        { type: "steer", task: "t1", state: "taken" },
      ],
      paused,
    );
    expect(state).toMatchObject({ phase: "paused", resumeTo: "thinking", confirm: null });
    expect(reduce(state, { type: "resumed", task: "t1" }).phase).toBe("thinking");
  });

  it("puts each instruction the agent read after the steps that came before it", () => {
    const state = run(
      [
        { type: "ui/steer", text: "Not 30, make it 20" },
        { type: "steer", task: "t1", state: "taken" },
        { type: "step", task: "t1", n: 2, title: "Clearing the field", dry: false },
        { type: "steer", task: "t1", state: "read" },
      ],
      working(),
    );
    expect(state.steering).toMatchObject({ state: "read", after: 2 });
    expect(state.instructions).toEqual([{ text: "Not 30, make it 20", state: "read", after: 2 }]);
    expect(state.steps).toHaveLength(2); // the history counts steps, not instructions
  });

  it("takes the whole of a spoken sentence as the request itself, and what was typed meanwhile as its changes", () => {
    const whole: OverlayInput = { type: "steer", task: "t1", state: "taken", whole: true };
    const state = run([{ type: "ui/steer", text: "Export this report and mail it" }, whole], submitted());
    expect(state).toMatchObject({ phase: "thinking", request: "Export this report and mail it", steering: null, instructions: [] });
    const paused = run([{ type: "paused", task: "t1", reason: "Paused", resumable: true }, { type: "ui/steer", text: "All of it" }, whole], submitted());
    expect(paused).toMatchObject({ phase: "paused", resumeTo: "thinking", request: "All of it" });
    const typed: OverlayInput[] = [{ type: "ui/steer", text: "Use blue" }, { type: "steer", task: "t1", state: "taken" }];
    const both = run([...typed, { type: "ui/steer", text: "All of it" }, whole], submitted());
    expect(both.request).toBe("All of it");
    expect(both.instructions.map((given) => given.text)).toEqual(["Use blue"]);
    // Nothing was sent, so nothing is the whole of it.
    expect(reduce(submitted(), whole).request).toBe("Export this report");
  });

  it("ignores a steer event for another task, or with nothing sent", () => {
    const state = working();
    expect(reduce(state, { type: "steer", task: "t1", state: "taken" })).toBe(state);
    const sending = reduce(state, { type: "ui/steer", text: "Not 30" });
    expect(reduce(sending, { type: "steer", task: "t9", state: "taken" })).toBe(sending);
  });

  it("gives the words back when the task ends before the bridge answered, and shows nothing of a run after it", () => {
    // (review of 462c7cf) The words raced the end of the run: the bridge's answer comes after done, and the
    // overlay must not take the task as running again.
    const state = run(
      [
        { type: "ui/steer", text: "Not 30" },
        { type: "done", task: "t1", summary: "ok", steps: 1 },
        { type: "steer", task: "t1", state: "not_taken" },
        { type: "thinking", task: "t1" },
        { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" },
      ],
      working(),
    );
    expect(state).toMatchObject({ phase: "done", confirm: null, steering: { text: "Not 30", state: "ended" } });
  });

  it("takes one change at a time", () => {
    const sending = reduce(working(), { type: "ui/steer", text: "Not 30" });
    expect(reduce(sending, { type: "ui/steer", text: "Make it 20" })).toBe(sending);
  });

  it("shows two changes the agent read, in order", () => {
    const state = run(
      [
        { type: "ui/steer", text: "Not 30" },
        { type: "steer", task: "t1", state: "taken" },
        { type: "ui/steer", text: "Make it 20" },
        { type: "steer", task: "t1", state: "taken" },
        { type: "steer", task: "t1", state: "read" },
      ],
      working(),
    );
    expect(state.instructions.map((given) => [given.text, given.after])).toEqual([
      ["Not 30", 1],
      ["Make it 20", 1],
    ]);
  });

  it("forgets the instructions with the task", () => {
    const state = run(
      [
        { type: "ui/steer", text: "Not 30" },
        { type: "steer", task: "t1", state: "taken" },
        { type: "ui/stop" },
      ],
      working(),
    );
    expect(state).toMatchObject({ steering: null, instructions: [] });
  });

  it("gives back words it took but had not read yet when the task ends, so they are not lost", () => {
    const taken: OverlayInput[] = [
      { type: "ui/steer", text: "Not 30" },
      { type: "steer", task: "t1", state: "taken" },
    ];
    for (const end of [
      { type: "done", task: "t1", summary: "Typed 30", steps: 1 },
      { type: "failed", task: "t1", reason: "Timed out", detail: "" },
    ] as const) {
      const state = run([...taken, end], working());
      expect(state.steering).toEqual({ text: "Not 30", state: "ended", after: null });
      expect(state.instructions).toEqual([]);
    }
  });

  it("gives them back too when voice withdraws the task, in the open prompt", () => {
    const typed: OverlayInput = { type: "ui/steer", text: "Not 30" };
    const withdrawn: OverlayInput = { type: "stopped", task: "t1", withdrawn: true };
    for (const before of [[typed], [typed, { type: "steer", task: "t1", state: "taken" }]] as OverlayInput[][]) {
      expect(run([...before, withdrawn], working())).toMatchObject({ phase: "prompt", view: "panel", draft: "Not 30", typed: true });
    }
    expect(run([withdrawn], working())).toMatchObject({ draft: "", typed: false });
  });

  it("keeps a change it read and gives back only the one it had not", () => {
    const state = run(
      [
        { type: "ui/steer", text: "Not 30" },
        { type: "steer", task: "t1", state: "taken" },
        { type: "steer", task: "t1", state: "read" },
        { type: "ui/steer", text: "Make it 20" },
        { type: "steer", task: "t1", state: "taken" },
        { type: "done", task: "t1", summary: "Typed 25", steps: 1 },
      ],
      working(),
    );
    expect(state.instructions.map((given) => given.text)).toEqual(["Not 30"]);
    expect(state.steering).toMatchObject({ text: "Make it 20", state: "ended" });
  });

  it("drops the pointers of the old guide once the agent takes a new instruction", () => {
    const mark = (n: number, title: string) =>
      ({ type: "guide", task: "t1", n, total: 2, title, shape: "circle", x: 10, y: 20, w: 30, h: 40, label: `${n}` }) as const;
    const guiding = run([mark(1, "Click Delete"), mark(2, "Confirm")], submitted("guide"));
    const taken = run(
      [
        { type: "ui/steer", text: "Archive it instead" },
        { type: "steer", task: "t1", state: "taken" },
      ],
      guiding,
    );
    expect(taken).toMatchObject({ phase: "thinking", guide: null, guides: [], guideIndex: 0 });
    expect(reduce(taken, mark(1, "Click Archive"))).toMatchObject({ phase: "guiding", guide: { title: "Click Archive" } });
  });

  it("drops the old guide's pointers too when the words come while the guide is paused", () => {
    const mark = { type: "guide", task: "t1", n: 1, total: 2, title: "Click Delete", shape: "circle", x: 1, y: 2, w: 3, h: 4, label: "1" } as const;
    const paused = run([mark, { type: "paused", task: "t1", reason: "Paused", resumable: true }], submitted("guide"));
    const taken = run(
      [
        { type: "ui/steer", text: "Archive it instead" },
        { type: "steer", task: "t1", state: "taken" },
      ],
      paused,
    );
    expect(taken).toMatchObject({ phase: "paused", resumeTo: "thinking", guide: null, guides: [], guideIndex: 0 });
    expect(reduce(taken, { type: "resumed", task: "t1" })).toMatchObject({ phase: "thinking", guide: null });
  });

  it("gives back several words as one line, with spaces", () => {
    const state = run(
      [
        { type: "ui/steer", text: "Not 30" },
        { type: "steer", task: "t1", state: "taken" },
        { type: "ui/steer", text: "Make it 20" },
        { type: "done", task: "t1", summary: "Typed 30", steps: 1 },
      ],
      working(),
    );
    expect(state.steering).toMatchObject({ text: "Not 30 Make it 20", state: "ended" });
  });

  it("takes no new instruction for a guide the agent has finished, while the person goes through it", () => {
    const mark = { type: "guide", task: "t1", n: 1, total: 1, title: "Click Delete", shape: "circle", x: 1, y: 2, w: 3, h: 4, label: "1" } as const;
    const live = run([mark], submitted("guide"));
    expect(takesSteering(live)).toBe(true);
    const finished = reduce(live, { type: "done", task: "t1", summary: "That's how", steps: 0 });
    expect(finished.phase).toBe("guiding");
    expect(takesSteering(finished)).toBe(false);
    expect(reduce(finished, { type: "ui/steer", text: "Archive it" })).toBe(finished);
  });

  it("says what the task was asked with the changes the agent read, for a retry, a follow-up and the history", () => {
    const state = run(
      [
        { type: "ui/steer", text: "Not 30, enter 20" },
        { type: "steer", task: "t1", state: "taken" },
        { type: "steer", task: "t1", state: "read" },
        { type: "ui/steer", text: "Never mind" },
        { type: "steer", task: "t1", state: "taken" },
        { type: "failed", task: "t1", reason: "Timed out", detail: "" },
      ],
      working(),
    );
    expect(adoptedRequest(state)).toBe("Export this report\n\nChanged while it ran: Not 30, enter 20");
    const next = reduce(state, { type: "ui/submit", task: "t2", text: "Now email it", at: 2_000 });
    expect(next.turns).toEqual([{ task: "t1", request: adoptedRequest(state), summary: "Timed out" }]);
    expect(adoptedRequest(submitted())).toBe("Export this report");
  });
});

describe("the request cloud voice queued", () => {
  const voiceOn: OverlayInput = { type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" };

  it("keeps why voice ended when the next bridge says that voice is off", () => {
    const off = { type: "live_voice", on: false, connected: false, spent_usd: 0 } as const;
    const lost = "Voice stopped with the agent. Turn Cloud voice on again.";
    const ended = run([voiceOn, { ...off, reason: lost }]);
    expect(reduce(ended, { ...off, reason: "" }).liveVoice.note).toBe(lost);
    expect(reduce(ended, { ...off, reason: "Not available." }).liveVoice.note).toBe("Not available.");
    expect(reduce(ended, voiceOn).liveVoice.note).toBe("");
    const noted = run([voiceOn, { type: "voice_intent", intent: "cancel_next", text: "", heard: "never mind", done: true, note: "" }]);
    expect(reduce(noted, { ...off, reason: "" }).liveVoice.note).toBe("");
    expect(reduce(noted, { ...off, connected: true, reason: "" }).liveVoice.connected).toBe(false);
  });
  it.each(["GPT-Live needs OPENAI_API_KEY.", "Voice input stopped. Try again."])("drops \"%s\" when the next bridge says that voice is off", (reason) => {
    const off = { type: "live_voice", on: false, connected: false, spent_usd: 0 } as const;
    for (const before of [[], [voiceOn]]) {
      expect(reduce(run([...before, { ...off, reason }]), { ...off, reason: "" }).liveVoice.note).toBe("");
    }
  });
  it("is kept from voice_queue, dropped at count 0, and cleared when cloud voice turns off", () => {
    const on = run([voiceOn]);
    expect(on.voiceNext).toBeNull();
    const queued = reduce(on, { type: "voice_queue", text: "open notes", count: 2 });
    expect(queued.voiceNext).toEqual({ text: "open notes", count: 2 });
    expect(reduce(queued, { type: "voice_queue", text: "", count: 0 }).voiceNext).toBeNull();
    expect(reduce(queued, { type: "live_voice", on: false, connected: false, spent_usd: 0, reason: "off" }).voiceNext).toBeNull();
  });

  it("says a cancelled next request in the note", () => {
    const next = reduce(run([voiceOn]), { type: "voice_intent", intent: "cancel_next", text: "", heard: "never mind that", done: true, note: "" });
    expect(next.liveVoice.note).toBe('Heard "never mind that": next request cancelled');
  });
});

describe("the first microphone frame", () => {
  const on: OverlayInput = { type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" };
  const first: OverlayInput = { type: "voice_listening" };

  it("counts only while voice is on, the bar is open and every app is shared", () => {
    expect(run([{ type: "ui/open" }, on, first]).liveVoice.listening).toBe(true);
    expect(run([{ type: "ui/open" }, first]).liveVoice.listening).toBe(false);
    expect(run([on, first]).liveVoice.listening).toBe(false);
    const shared = run([{ type: "ui/open" }, on]);
    expect(reduce({ ...shared, sharing: { kind: "unpicked" } }, first).liveVoice.listening).toBe(false);
  });
});

describe("the voice alert", () => {
  const voiceOn: OverlayInput = { type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" };
  const alert: OverlayInput = { type: "voice_alert", text: "Didn't get that request: say it again" };
  const started: OverlayInput[] = [{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "Export this report", at: 0 }];

  it("is kept through later voice events until its own expiry clears it", () => {
    const shown = run([...started, voiceOn, alert]);
    expect(shown.voiceAlert).toBe("Didn't get that request: say it again");
    const later = run([{ type: "voice_listening" }, voiceOn, { type: "step", task: "t1", n: 1, title: "Typing", dry: false }], shown);
    expect(later.voiceAlert).toBe("Didn't get that request: say it again");
    expect(reduce(later, { type: "ui/voiceAlertExpired", text: "Didn't get that request: say it again" }).voiceAlert).toBe("");
  });

  it("is not cleared by an older alert's expiry", () => {
    const newer = run([...started, voiceOn, alert, { type: "voice_alert", text: "Didn't get that change: say it again" }]);
    expect(reduce(newer, { type: "ui/voiceAlertExpired", text: "Didn't get that request: say it again" }).voiceAlert)
      .toBe("Didn't get that change: say it again");
  });

  it("is ignored while cloud voice is off", () => {
    expect(run([...started, alert]).voiceAlert).toBe("");
  });
});

describe("words heard for a follow-up", () => {
  const done: OverlayInput[] = [
    { type: "ui/open" },
    { type: "ui/submit", task: "t1", text: "Export", at: 0 },
    { type: "done", task: "t1", summary: "Saved", steps: 1 },
  ];
  const heard: OverlayInput = { type: "heard", task: "", text: "now email", final: false };

  it("show in the entry of a finished task the person opened", () => {
    expect(run([...done, { type: "ui/open" }, heard]).draft).toBe("now email");
  });

  it("never replace a change the task gave back when it ended", () => {
    const back = run([
      { type: "ui/open" },
      { type: "ui/submit", task: "t1", text: "Export", at: 0 },
      { type: "ui/open" },
      { type: "ui/typed", text: "as a PDF" },
      { type: "ui/steer", text: "as a PDF" },
      { type: "done", task: "t1", summary: "Saved", steps: 1 },
      { type: "ui/open" },
      heard,
    ]);
    expect([back.steering?.state, back.draft]).toEqual(["ended", "as a PDF"]);
  });

  it("never replace a change the agent did not take", () => {
    const back = run([
      { type: "ui/open" },
      { type: "ui/submit", task: "t1", text: "Export", at: 0 },
      { type: "ui/steer", text: "as a PDF" },
      { type: "steer", task: "t1", state: "not_taken" },
      { type: "done", task: "t1", summary: "Saved", steps: 1 },
      { type: "ui/open" },
      heard,
    ]);
    expect(back.draft).toBe("as a PDF");
  });

  it("show again after typed text was sent, as a task or as a change", () => {
    const typed = (text: string): OverlayInput => ({ type: "ui/typed", text });
    const [open, submit, end] = done as [OverlayInput, OverlayInput, OverlayInput];
    expect(run([open, typed(" Export "), submit, end, { type: "ui/open" }, heard]).draft).toBe("now email");
    const read: OverlayInput[] = [{ type: "steer", task: "t1", state: "taken" }, { type: "steer", task: "t1", state: "read" }];
    expect(run([open, submit, typed("as a PDF "), { type: "ui/steer", text: "as a PDF" }, ...read, end, { type: "ui/open" }, heard]).draft).toBe("now email");
  });

  it("never replace typed text that waited through a closed bar", () => {
    const typed: OverlayInput = { type: "ui/typed", text: "in colour" };
    expect(run([{ type: "ui/open" }, typed, { type: "ui/close" }, { type: "ui/open" }, heard]).draft).toBe("in colour");
    expect(run([{ type: "ui/open" }, heard, typed, { type: "ui/close" }, { type: "ui/open" }]).draft).toBe("in colour");
    expect(run([{ type: "ui/open" }, heard, { type: "ui/close" }, { type: "ui/open" }]).draft).toBe("");
  });

  it("changes nothing to close a bar that is already on the pill", () => {
    const over = run(done);
    expect(reduce(over, { type: "ui/close" })).toBe(over);
  });

  it("are not taken on the pill, though the mic is turned on there", () => {
    expect(run([...done, { type: "ui/toggleMic" }, { type: "ui/toggleMic" }, heard]).draft).toBe("");
  });

  it("stay the person's to replace after cloud voice put a task in the box", () => {
    const drafted = run([{ type: "ui/open" }, { type: "ui/typed", text: "in colour" }, { type: "ui/draft", text: "open notes" }]);
    expect([drafted.draft, drafted.typed]).toEqual(["open notes", false]);
  });

  it("change nothing on the pill", () => {
    expect(run([...done, heard]).draft).toBe("");
  });
});

describe("the drawers", () => {
  const toggle = (drawer: "voice" | "history"): OverlayInput => ({ type: "ui/toggleDrawer", drawer });
  const started: OverlayInput[] = [{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "Export this report", at: 0 }];
  const ask: OverlayInput = { type: "confirm", task: "t1", id: "c1", question: "Send?", allow: "Send" };

  it("open one at a time, and close from the same button", () => {
    const voice = run([{ type: "ui/open" }, toggle("voice")]);
    expect(voice.drawer).toBe("voice");
    expect(reduce(voice, toggle("history")).drawer).toBe("history");
    expect(reduce(voice, toggle("voice")).drawer).toBeNull();
  });

  it("do not open where no panel shows them", () => {
    expect(run([toggle("history")]).drawer).toBeNull();
    expect(reduce(initialState({ defaultView: "panel" }), toggle("history")).drawer).toBeNull();
    expect(run([...started, toggle("history")]).drawer).toBeNull();
  });

  it("close when a task starts, the panel closes, or a question comes, and stay closed over the question", () => {
    expect(run([{ type: "ui/open" }, toggle("voice"), ...started.slice(1)]).drawer).toBeNull();
    const running = run([...started, { type: "ui/open" }, toggle("history")]);
    expect(running.drawer).toBe("history");
    expect(reduce(running, { type: "ui/close" }).drawer).toBeNull();
    const asked = reduce(running, ask);
    expect(asked.drawer).toBeNull();
    expect(reduce(asked, toggle("history")).drawer).toBeNull();
  });

  it("close when a pause over a question ends", () => {
    const paused = run([...started, { type: "ui/open" }, ask, { type: "paused", task: "t1", reason: "Paused", resumable: true }, toggle("voice")]);
    expect(paused.drawer).toBe("voice");
    const back = reduce(paused, { type: "resumed", task: "t1" });
    expect([back.phase, back.drawer]).toEqual(["confirm", null]);
  });
});

describe("a past request put back in the box", () => {
  const voice: OverlayInput = { type: "live_voice", voice_provider: "qwen", on: true, connected: true, spent_usd: 0, reason: "" };

  it("starts afresh, so it does not follow up the task on screen, and keeps the voice session and the mode", () => {
    const done = run([
      { type: "ui/open" }, voice, { type: "voice_listening" }, { type: "ui/setMode", mode: "guide" },
      { type: "ui/submit", task: "t1", text: "One", at: 0 }, { type: "done", task: "t1", summary: "ok", steps: 1 },
      { type: "ui/open" }, { type: "ui/toggleDrawer", drawer: "history" },
    ]);
    const next = reduce(done, { type: "ui/reuse", text: "Two" });
    expect(next).toMatchObject({ phase: "prompt", task: null, draft: "Two", drawer: null, view: "panel", focused: true, mode: "guide", turns: [] });
    expect(next.liveVoice).toEqual(done.liveVoice);
  });

  it("turns the microphone off: a spoken sentence would replace the request and run", () => {
    expect(reduce(run([{ type: "ui/open" }]), { type: "ui/reuse", text: "Two" }).micOn).toBe(false);
  });

  it("changes nothing while a task runs", () => {
    const running = run([{ type: "ui/open" }, { type: "ui/submit", task: "t1", text: "One", at: 0 }]);
    expect(reduce(running, { type: "ui/reuse", text: "Two" })).toBe(running);
  });
});

describe("what voice heard and did, as a note", () => {
  const note = (over: object): string => {
    const event = { type: "voice_intent", intent: "steer", text: "", heard: "", done: true, note: "", ...over } as OverlayInput;
    return reduce(initialState(), event).liveVoice.note;
  };

  it.each([
    [{ text: "OPEN MY NOTES", heard: "OPEN MY NOTES" }, 'Heard "Open my notes": steer "Open my notes"'],
    [{ text: "Open it", heard: "", done: false, note: "busy" }, 'steer "Open it" (not done: busy)'],
    [{ intent: "resume" }, "resume"],
    [{ intent: "answer", note: "allowed" }, "allowed"],
    [{ intent: "answer" }, "answer"],
    [{ intent: "answer", done: false, note: "say yes or no" }, "answer (not done: say yes or no)"],
    [{ intent: "resume", note: "allowed" }, "resume"],
  ])("%j", (over, said) => expect(note(over)).toBe(said));
});
