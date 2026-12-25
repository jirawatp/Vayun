import type { Phase } from "../core/overlayState";
import { attachDrag, type DragCommands } from "./barDrag";
import type { Schedule } from "./barSizer";
import { el, setAttr, setShown, setText } from "./dom";
import { localSprite, motionFor, type Motion } from "./mascotSprite";
import type { ForwardedState, Invoker } from "./shellSync";

export type Pose = "sitting" | "peek" | "left" | "laptop" | "hop" | "happy" | "sleepy";

/** Glide's pose for each phase: idle naps on a cloud, work carries the laptop, attention hops, done rolls, failed crashes. */
const POSES: Record<Phase, Pose> = {
  idle: "sitting",
  prompt: "peek",
  thinking: "left",
  working: "laptop",
  guiding: "left",
  paused: "hop",
  confirm: "hop",
  undone: "hop",
  done: "happy",
  failed: "sleepy",
  stopped: "sitting",
};

export const poseFor = (state: ForwardedState): Pose => POSES[state.phase];

function headline(state: ForwardedState): string {
  switch (state.phase) {
    case "idle":
      return "";
    case "prompt":
      return "Listening";
    case "thinking":
      return "Thinking";
    case "working":
      return state.step?.title ?? "Working";
    case "guiding":
      return state.guide?.title ?? "Guiding";
    case "confirm":
      return state.confirm?.question ?? "";
    default:
      return state.message;
  }
}

const MASCOT_DRAG: DragCommands = { begin: "begin_mascot_drag", move: "drag_mascot", end: "end_mascot_drag" };

/** Keep the same button, its focus and its pointer capture when the local artwork arrives. */
export function createMascotView(
  root: HTMLElement, shell: Invoker, schedule: Schedule, sheet?: Promise<unknown>,
): (state: ForwardedState) => void {
  const picture = el("img", { alt: "", draggable: "false" });
  const button = el("button", { type: "button", class: "mascot" }, [picture]);
  const question = el("span", { class: "mascot-question", dir: "auto", "aria-live": "polite", "aria-atomic": "true" });
  const action = el("span", { class: "mascot-action" });
  const review = el("button", { type: "button", class: "mascot-review", hidden: "" }, [question, action]);
  let waiting = false;
  const openPanel = (): void => { void shell.invoke("mascot_clicked", { review: true }); };
  review.addEventListener("click", () => {
    if (!review.hidden) openPanel();
  });
  const wasDragged = attachDrag(button, shell, MASCOT_DRAG, () => true, schedule);
  button.addEventListener("click", (event) => {
    // A click from the keyboard has no detail, and follows no press.
    if (event.detail !== 0 && wasDragged()) return;
    if (waiting) openPanel();
    else void shell.invoke("mascot_clicked");
  });
  button.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    void shell.invoke("mascot_menu");
  });
  root.replaceChildren(button, review);
  let shown: Pose | undefined;
  let crashes = 0;
  let latest: Motion = "idle";
  let sprite: ((motion: Motion) => void) | undefined;
  if (sheet) {
    // Avoid flashing the owl at startup, but never leave an invisible button if loading stalls.
    picture.hidden = true;
    const fallback = window.setTimeout(() => { picture.hidden = false; }, 1000);
    void localSprite(sheet, button, wasDragged).then((draw) => {
      window.clearTimeout(fallback);
      if (!draw) {
        picture.hidden = false;
        return;
      }
      sprite = draw;
      draw(latest);
    });
  }
  return (state) => {
    latest = motionFor(state);
    const pose = poseFor(state);
    const line = headline(state);
    waiting = state.phase === "confirm" || state.phase === "paused";
    const ask = state.phase === "confirm" && state.confirm !== null;
    setAttr(root, "data-pose", pose);
    setAttr(root, "data-question-right", ask && state.questionRight ? "true" : null);
    setShown(review, ask);
    setText(question, ask ? line : "");
    setText(action, ask ? (/[\u0e00-\u0e7f]/u.test(line) ? "เปิดดูและตอบ" : "Review and answer") : "");
    if (sprite) {
      sprite(latest);
    } else if (pose !== shown) {
      shown = pose;
      // The crash plays once and Glide stays down; a fresh copy per failure plays it again.
      const replay = pose === "sleepy" ? `?crash=${++crashes}` : "";
      picture.setAttribute("src", `/mascot/glide-${pose}.svg${replay}`);
    }
    setAttr(button, "aria-label", line === "" ? "Vayun: ready. Click to open." : `Vayun: ${line}`);
  };
}
