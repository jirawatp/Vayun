import type { ConfirmRequest, OverlayState } from "../core/overlayState";
import { marksFor, type Marks } from "../core/ring";
import { windowEffects, type WindowEffect } from "../core/windowEffects";

export interface Invoker {
  invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
}

function call(shell: Invoker, effect: WindowEffect): void {
  switch (effect.type) {
    case "show":
      void shell.invoke("show_bar");
      return;
    case "hide":
      void shell.invoke("hide_bar");
      return;
    case "takeFocus":
      void shell.invoke("take_focus");
      return;
    case "returnFocus":
      void shell.invoke("return_focus");
      return;
    case "escape":
      void shell.invoke("set_escape", { on: effect.on });
      return;
    case "record":
      void shell.invoke("record_history", { entry: effect.entry });
      return;
  }
}

/** The ink and mascot need only the current frame. Never send the history, input or voice transcript. */
export type ForwardedState = Pick<OverlayState, "phase" | "fromAgent" | "step" | "guide" | "message"> & {
  confirm: Pick<ConfirmRequest, "id" | "question" | "preview" | "screenText"> | null;
  liveVoice: { on: boolean };
  /** The shell can put the question to the right if the avatar is close to a screen's left edge. */
  questionRight?: boolean;
};

export function forwardedState(state: OverlayState): ForwardedState {
  const { phase, fromAgent, message } = state;
  const ask = phase === "confirm" ? state.confirm : null;
  return {
    phase, fromAgent, message,
    step: phase === "working" ? state.step : null,
    guide: phase === "guiding" ? state.guide : null,
    confirm: ask && { id: ask.id, question: ask.question, preview: null, screenText: [] },
    liveVoice: { on: state.liveVoice.on },
  };
}

function sameFrame(a: ForwardedState | null, b: ForwardedState): boolean {
  return a !== null && a.phase === b.phase && a.fromAgent === b.fromAgent && a.message === b.message &&
    a.step === b.step && a.guide === b.guide && a.liveVoice.on === b.liveVoice.on &&
    a.confirm?.id === b.confirm?.id && a.confirm?.question === b.confirm?.question;
}

const sameMarks = (a: Marks | null, b: Marks): boolean => a !== null && a.ring === b.ring && a.ink === b.ink;

/** Keeps the desktop shell in step with the overlay: windows, focus, Esc, history, the edge ring and the ink. */
export function createShellSync(shell: Invoker): (state: OverlayState) => void {
  let previous: OverlayState | null = null;
  let frame: ForwardedState | null = null;
  let marks: Marks | null = null;
  return (state) => {
    const nextFrame = forwardedState(state);
    if (!sameFrame(frame, nextFrame)) void shell.invoke("forward_state", { state: nextFrame });
    frame = nextFrame;
    const next = marksFor(state);
    // Only on a change: the shell then shows, hides or recolours native windows.
    if (!sameMarks(marks, next)) void shell.invoke("set_marks", { marks: next });
    marks = next;
    if (previous !== null) for (const effect of windowEffects(previous, state)) call(shell, effect);
    previous = state;
  };
}
