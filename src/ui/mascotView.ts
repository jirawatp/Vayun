import type { OverlayState, Phase } from "../core/overlayState";
import { attachDrag, type DragCommands } from "./barDrag";
import type { Schedule } from "./barSizer";
import { el } from "./dom";
import type { Invoker } from "./shellSync";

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

export const poseFor = (state: OverlayState): Pose => POSES[state.phase];

function headline(state: OverlayState): string {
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

/** Glide shows by its pose how the task is going. Clicking it opens the bar, dragging moves it, a right click opens its menu. */
export function createMascotView(root: HTMLElement, shell: Invoker, schedule: Schedule): (state: OverlayState) => void {
  const picture = el("img", { alt: "", draggable: "false" });
  const button = el("button", { type: "button", class: "mascot" }, [picture]);
  const wasDragged = attachDrag(button, shell, MASCOT_DRAG, () => true, schedule);
  button.addEventListener("click", (event) => {
    // A click from the keyboard has no detail, and follows no press.
    if (event.detail === 0 || !wasDragged()) void shell.invoke("mascot_clicked");
  });
  button.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    void shell.invoke("mascot_menu");
  });
  root.replaceChildren(button);
  let shown: Pose | undefined;
  let crashes = 0;
  return (state) => {
    const pose = poseFor(state);
    const line = headline(state);
    root.dataset["pose"] = pose;
    if (pose !== shown) {
      shown = pose;
      // The crash plays once and Glide stays down; a fresh copy per failure plays it again.
      const replay = pose === "sleepy" ? `?crash=${++crashes}` : "";
      picture.setAttribute("src", `/mascot/glide-${pose}.svg${replay}`);
    }
    button.setAttribute("aria-label", line === "" ? "Vayun: ready. Click to open." : `Vayun: ${line}`);
  };
}
