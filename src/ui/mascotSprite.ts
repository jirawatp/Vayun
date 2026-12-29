import type { OverlayState } from "../core/overlayState";
import { el } from "./dom";

// An 8 × 11 sheet of 192 × 208 cells. Each row ends at its last drawn frame.
type Frame = [row: number, column: number, ms: number];
const strip = (row: number, ...holds: number[]): Frame[] => holds.map((ms, column) => [row, column, ms]);
const blink = strip(0, 2400, 110, 65, 95, 90, 1650);
const run = [95, 80, 80, 95, 95, 80, 80, 95];
const wave = strip(3, 80, 140, 150, 130);
const tilt = strip(8, 100, 160, 460, 320, 100, 160);
const bow = strip(5, 100, 90, 110, 120, 250, 110, 110, 130);
const look = [180, 120, 120, 260, 110, 110, 110, 120];

interface Clip {
  frames: Frame[];
  still: number;
  once?: boolean;
}

export const clips = {
  idle: { frames: blink, still: 0 },
  listen: { frames: [...tilt, ...blink], still: 2 },
  think: { frames: strip(7, 460, 340, 680, 220, 520, 660), still: 0 },
  scan: { frames: [...strip(9, ...look), ...strip(10, ...look)], still: 3 },
  right: { frames: strip(1, ...run), still: 0 },
  left: { frames: strip(2, ...run), still: 0 },
  guide: { frames: strip(6, 100, 140, 190, 200, 550, 2300), still: 1 },
  ask: { frames: [...wave, [3, 1, 160], [3, 2, 150], [3, 3, 110], ...blink], still: 2 },
  pause: { frames: [[5, 1, 300], [5, 2, 1800], [5, 1, 300], [5, 0, 1150]], still: 1 },
  undo: { frames: [...strip(2, ...run), ...tilt], still: 0, once: true },
  done: { frames: [...strip(4, 105, 105, 200, 115, 135), ...wave], still: 2, once: true },
  failed: { frames: [...bow, [8, 1, 140], [8, 2, 180]], still: 3, once: true },
  stop: { frames: [[5, 3, 120], [5, 4, 200], [5, 6, 170], [0, 0, 100]], still: 2, once: true },
} satisfies Record<string, Clip>;

export type Motion = keyof typeof clips;

export function motionFor(state: Pick<OverlayState, "phase" | "fromAgent" | "step">): Motion {
  switch (state.phase) {
    case "idle": return "idle";
    case "prompt": return "listen";
    case "thinking": return "think";
    case "working":
      // Drive reports observe as a step. Its title is a visual hint only.
      if (state.fromAgent && state.step?.title.startsWith("Looking at ")) return "scan";
      return state.step?.dry ? "think" : "right";
    case "guiding": return "guide";
    case "confirm": return "ask";
    case "paused": return "pause";
    case "undone": return "undo";
    case "done": return "done";
    case "failed": return "failed";
    case "stopped": return "stop";
  }
}

function position([row, column]: Frame): string {
  return `translate(${(-100 * column) / 8}%, ${(-100 * row) / 11}%)`;
}

/**
 * Steps between complete cells; a one-shot reaction holds its last. A timer wakes the page only when the picture changes,
 * where a running browser animation wakes it for every frame of the screen, however long a cell is held.
 */
function play(image: HTMLImageElement, clip: Clip, reduced: boolean): (() => void) | undefined {
  if (reduced) {
    image.style.transform = position(clip.frames[clip.still]!);
    return;
  }
  let timer: ReturnType<typeof setTimeout>;
  let due = performance.now();
  const step = (index: number): void => {
    const frame = clip.frames[index]!;
    image.style.transform = position(frame);
    if (clip.once && index === clip.frames.length - 1) return;
    // From when it was due, so late timers do not add up; a page that slept goes on from now.
    const now = performance.now();
    due = Math.max(due + frame[2], now);
    timer = setTimeout(() => step((index + 1) % clip.frames.length), due - now);
  };
  step(0);
  return () => clearTimeout(timer);
}

export async function localSprite(
  sheet: Promise<unknown>, button: HTMLButtonElement, wasDragged: () => boolean,
): Promise<((motion: Motion) => void) | undefined> {
  const image = el("img", { alt: "", draggable: "false" });
  try {
    const url = await sheet;
    if (typeof url !== "string" || !url.startsWith("data:image/png;base64,")) return;
    image.src = url;
    await image.decode();
    if (image.naturalWidth !== 1536 || image.naturalHeight !== 2288) return;
  } catch {
    return; // Missing or unreadable artwork keeps the bundled mascot.
  }
  const cell = el("span", { class: "mascot-cell" }, [image]);
  const signal = el("span", { class: "mascot-signal", "aria-hidden": "true" });
  button.replaceChildren(cell, signal);
  const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  let stop: (() => void) | undefined;
  let current: Motion | undefined;
  let task: Motion = "idle";
  let direction: "left" | "right" | undefined;
  function draw(force = false): void {
    const next = direction && (task === "idle" || task === "listen") ? direction : task;
    if (!force && next === current) return;
    current = next;
    button.dataset["motion"] = next;
    stop?.();
    stop = play(image, clips[next], reduced?.matches ?? false);
  }
  reduced?.addEventListener("change", () => draw(true));
  // attachDrag owns the threshold, pointer capture and all shell commands.
  let previousX: number | undefined;
  const release = (): void => {
    previousX = direction = undefined;
    draw();
  };
  button.addEventListener("pointerdown", (event) => {
    if (event.button === 0) previousX = event.screenX;
  });
  button.addEventListener("pointermove", (event) => {
    if (previousX === undefined) return;
    if (!(event.buttons & 1)) return release();
    if (!wasDragged()) return;
    if (Math.abs(event.screenX - previousX) >= 3) {
      direction = event.screenX < previousX ? "left" : "right";
      previousX = event.screenX;
      draw();
    }
  });
  for (const event of ["pointerup", "pointercancel", "lostpointercapture"]) button.addEventListener(event, release);
  return (motion) => {
    task = motion;
    draw();
  };
}
