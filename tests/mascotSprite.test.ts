import { afterEach, describe, expect, it, vi } from "vitest";
import { initialState, type Phase } from "../src/core/overlayState";
import { clips, motionFor, type Motion } from "../src/ui/mascotSprite";
import { createMascotView } from "../src/ui/mascotView";

describe("personal mascot", () => {
  it("selects a pose for each phase even when the previous step remains in the overlay", () => {
    const expected: Record<Phase, Motion> = {
      idle: "idle", prompt: "listen", thinking: "think", working: "right", guiding: "guide",
      paused: "pause", confirm: "ask", undone: "undo", failed: "failed", stopped: "stop", done: "done",
    };
    for (const phase of Object.keys(expected) as Phase[]) {
      expect(motionFor({ ...initialState(), phase, step: { title: "Export", dry: false, n: 1 } })).toBe(expected[phase]);
    }
  });

  it("shows the scan only for a Drive step, and never in place of a confirmation", () => {
    const working = { ...initialState(), phase: "working" as const, fromAgent: true };
    const step = { title: "Looking at the screen", dry: false, n: 1 };
    expect(motionFor({ ...working, step })).toBe("scan");
    expect(motionFor({ ...working, step: { ...step, title: "Looking at Notes" } })).toBe("scan");
    // The native Windows build names every look like this, see session/words.rs.
    for (const title of ["Looking at Notes in the background", "Looking at the window in front", "Looking at Notes · “Check the total”"]) {
      expect(motionFor({ ...working, step: { ...step, title } })).toBe("scan");
    }
    expect(motionFor({ ...working, step: { ...step, title: "Notes · click · “Looking at Notes”" } })).toBe("right");
    expect(motionFor({ ...working, step, phase: "confirm" })).toBe("ask");
    expect(motionFor({ ...working, step, fromAgent: false })).toBe("right");
    expect(motionFor({ ...working, step: { ...step, title: "Preview", dry: true } })).toBe("think");
  });

  it("never shows an empty cell or a blank reduced motion frame", () => {
    const lengths = [6, 8, 8, 4, 5, 8, 6, 6, 6, 8, 8];
    for (const { frames, still } of Object.values(clips)) {
      expect(frames[still]).toBeDefined();
      for (const [row, column, ms] of frames) {
        expect(column).toBeGreaterThanOrEqual(0);
        expect(column).toBeLessThan(lengths[row]!);
        expect(ms).toBeGreaterThan(0);
      }
    }
  });

  const sheet = "data:image/png;base64,AA==";
  function mount(value: Promise<unknown> = Promise.resolve(sheet)) {
    const root = document.createElement("div");
    const invoke = vi.fn(async () => undefined);
    const draw = createMascotView(root, { invoke }, (run) => run(), value);
    const show = (phase: Phase) => draw({ ...initialState(), phase });
    show("idle");
    return { show, invoke, button: root.querySelector("button")! };
  }

  function fakeImage(width = 1536) {
    const proto = HTMLImageElement.prototype;
    vi.spyOn(proto, "naturalWidth", "get").mockReturnValue(width);
    vi.spyOn(proto, "naturalHeight", "get").mockReturnValue(2288);
    const decode = vi.fn(async () => undefined);
    Object.assign(proto, { decode });
    return { decode };
  }

  /** What the page draws from now on: each cell and how long it stayed, for the given time. */
  function cellsDrawn(button: HTMLElement, forMs: number): [cell: string, ms: number][] {
    const seen: [string, number][] = [];
    for (let at = 0; at < forMs; at += 5) {
      const cell = button.querySelector("img")!.style.transform;
      const last = seen.at(-1);
      if (last?.[0] === cell) last[1] += 5;
      else seen.push([cell, 5]);
      vi.advanceTimersByTime(5);
    }
    return seen;
  }
  /** A cell's place on the sheet as the page writes it back. */
  function cell(row: number, column: number): string {
    const probe = document.createElement("i");
    probe.style.transform = `translate(${(-100 * column) / 8}%, ${(-100 * row) / 11}%)`;
    return probe.style.transform;
  }

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    Reflect.deleteProperty(HTMLImageElement.prototype, "decode");
  });

  it("keeps the button visible if a request for the local file stalls", () => {
    vi.useFakeTimers();
    const { button, show } = mount(new Promise(() => undefined));
    show("working");
    vi.advanceTimersByTime(1000);
    const fallback = button.querySelector("img")!;
    expect(fallback.hidden).toBe(false);
    expect(fallback.getAttribute("src")).toBe("/mascot/glide-laptop.svg");
  });

  it("keeps Glide on command failure, an external URL or a sheet with a different grid", async () => {
    const { decode } = fakeImage(100);
    const choices = [Promise.reject(new Error("unavailable")), Promise.resolve(null),
      Promise.resolve("https://example.invalid/mascot.png"), Promise.resolve(sheet)];
    const buttons = choices.map((choice) => mount(choice).button);
    await vi.waitFor(() => {
      for (const button of buttons) {
        expect(button.querySelector("img")!.hidden).toBe(false);
        expect(button.querySelector("img")!.getAttribute("src")).toBe("/mascot/glide-sitting.svg");
      }
    });
    expect(decode).toHaveBeenCalledTimes(1);
  });

  it("falls back on corrupt PNG pixels", async () => {
    const { decode } = fakeImage();
    decode.mockRejectedValueOnce(new Error("decode failed"));
    const { button } = mount();
    await vi.waitFor(() => expect(button.querySelector("img")!.hidden).toBe(false));
    expect(button.dataset.motion).toBeUndefined();
  });

  it("applies the latest state after decoding and plays a reaction only once per transition", async () => {
    vi.useFakeTimers();
    fakeImage();
    const { show, button, invoke } = mount();
    show("thinking");
    show("confirm");
    await vi.advanceTimersByTimeAsync(0);
    expect(button.dataset.motion).toBe("ask");
    show("done");
    show("done");
    const played = clips.done.frames.map(([row, column, ms]) => [cell(row, column), ms]);
    const drawn = cellsDrawn(button, 10_000);
    // The last cell is held, with nothing left to wake the page.
    expect(drawn.slice(0, -1)).toEqual(played.slice(0, -1));
    expect(drawn.at(-1)![0]).toBe(played.at(-1)![0]);
    expect(vi.getTimerCount()).toBe(0);
    button.click();
    expect(invoke.mock.calls).toEqual([["mascot_clicked"]]);
  });

  it("wakes the page once for each new cell, and repeats a clip without a pause", async () => {
    vi.useFakeTimers();
    fakeImage();
    const { button } = mount();
    await vi.advanceTimersByTimeAsync(0);
    expect(button.dataset.motion).toBe("idle");
    const wakes = vi.spyOn(globalThis, "setTimeout");
    const round = clips.idle.frames.reduce((sum, [, , ms]) => sum + ms, 0);
    const drawn = cellsDrawn(button, 2 * round);
    const once = clips.idle.frames.map(([row, column, ms]) => [cell(row, column), ms]);
    expect(drawn).toEqual([...once, ...once]);
    expect(wakes).toHaveBeenCalledTimes(2 * once.length);
    expect(vi.getTimerCount()).toBe(1);
  });

  it("faces the drag direction, cancels on lost capture and prioritizes the approval state", async () => {
    fakeImage();
    const { show, button, invoke } = mount();
    document.body.replaceChildren(button);
    await vi.waitFor(() => expect(button.dataset.motion).toBe("idle"));
    const move = (type: string, screenX: number) => button.dispatchEvent(
      new PointerEvent(type, { button: 0, buttons: 1, screenX, pointerId: 1 }),
    );
    move("pointerdown", 90);
    move("pointermove", 89);
    expect(button.dataset.motion).toBe("idle");
    move("pointermove", 66);
    expect(button.dataset.motion).toBe("left");
    move("pointermove", 80);
    expect(button.dataset.motion).toBe("right");
    show("confirm");
    expect(button.dataset.motion).toBe("ask");
    move("lostpointercapture", 80);
    show("idle");
    expect(button.dataset.motion).toBe("idle");
    expect(invoke).toHaveBeenLastCalledWith("end_mascot_drag");
  });

  it("respects a change in reduced motion while a reaction is playing", async () => {
    vi.useFakeTimers();
    fakeImage();
    const media = Object.assign(new EventTarget(), { matches: false });
    vi.stubGlobal("matchMedia", () => media);
    const { button, show } = mount();
    await vi.advanceTimersByTimeAsync(0);
    expect(button.dataset.motion).toBe("idle");
    expect(vi.getTimerCount()).toBe(1);
    media.matches = true;
    media.dispatchEvent(new Event("change"));
    expect(vi.getTimerCount()).toBe(0);
    show("done");
    expect(cellsDrawn(button, 3_000)).toEqual([[cell(4, 2), 3_000]]);
    expect(button.dataset.motion).toBe("done");
  });
});
