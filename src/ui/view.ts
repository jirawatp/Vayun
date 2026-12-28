import { el, setAttr, setShown, setText } from "./dom";
import { HistoryDrawer, type ReadHistory } from "./historyDrawer";
import { icon, type IconName } from "./icons";
import { alertText, elapsed, heardWords, inSentenceCase, stepMeta } from "../core/format";
import {
  awaitsInvite,
  blocksDictation,
  canAllow,
  canRunForReal,
  needsPanelReview,
  partsToSee,
  readyForReview,
  type AskPart,
  guideComplete,
  HANDS_BUSY,
  isRunning,
  PICTURE_MAX_SIDE,
  takesDictation,
  takesRequest,
  takesSteering,
  type LiveVoice,
  type OverlayState,
  type Phase,
} from "../core/overlayState";
import type { Intent } from "../core/intent";
import { isPreviewDataUrl, type OverlayMode, type VoiceState } from "../core/protocol";
import { tooLong } from "../core/requestLimit";
import { micIntent } from "../core/shortcutRouter";
import { NO_KEY_LABELS, type KeyLabels } from "../core/shortcuts";
import { MODES, modeInfo } from "./modes";
import { DEMO_MODES, demoInputError } from "./portableBar";
import { CLOUD_SOURCES } from "./voiceChecklist";
import { makerOf, VoiceDrawer, voiceActive } from "./voiceDrawer";
import { VOICE_UNAVAILABLE, type VoiceInfo } from "./voice";

export type { Intent };

export type Emit = (intent: Intent) => void;
export type Show = (state: OverlayState) => void;

/**
 * How the view tells what is within the panel's visible scroll area: where an element's top and bottom edges are,
 * in one set of coordinates for every element, and a way to look again once the page is laid out. A page that
 * cannot be seen at all (`hidden`: its window minimised, covered or on another Space) sees nothing, wherever its
 * parts are laid out; `onShown` says when it can be seen again.
 */
export interface Seeing {
  edges(node: Element): { top: number; bottom: number };
  later(run: () => void): void;
  hidden?(): boolean;
  onShown?(run: () => void): void;
  /** Says when the page stops being visible. */
  onHidden?(run: () => void): void;
  /** Milliseconds on a clock that only goes forward. */
  now(): number;
  /** Runs `run` once, `ms` from now. */
  after(ms: number, run: () => void): void;
}

const pageHidden = (): boolean => typeof document !== "undefined" && document.hidden;

/** Calls `run` once, the next time the page can be seen. */
function onceShown(run: () => void): void {
  const shown = (): void => {
    if (pageHidden()) return;
    document.removeEventListener("visibilitychange", shown);
    run();
  };
  document.addEventListener("visibilitychange", shown);
}

/** Runs `run` on the next frame, or on a timer if no frame comes first; once. */
function nextFrame(run: () => void): void {
  if (typeof requestAnimationFrame !== "function") {
    queueMicrotask(run);
    return;
  }
  // WebKit runs no animation frames in a page that is not on screen (seen in WKWebView offscreen,
  // qa/overlay-webkit), so a timer looks again too: whichever comes first, once.
  let done = false;
  const once = (): void => {
    if (done) return;
    done = true;
    run();
  };
  requestAnimationFrame(once);
  setTimeout(once, LOOK_AGAIN_MS);
}

export const PAGE_SEEING: Seeing = {
  edges: (node) => {
    const { top, bottom } = node.getBoundingClientRect();
    return { top, bottom };
  },
  // A hidden page waits until it can be seen: the timer must not count a covered window's parts as looked at.
  later: (run) => (pageHidden() ? onceShown(() => nextFrame(run)) : nextFrame(run)),
  hidden: pageHidden,
  onShown: (run) => {
    if (typeof document === "undefined") return;
    document.addEventListener("visibilitychange", () => {
      if (!pageHidden()) run();
    });
  },
  onHidden: (run) => {
    if (typeof document === "undefined") return;
    document.addEventListener("visibilitychange", () => {
      if (pageHidden()) run();
    });
  },
  now: () => (typeof performance !== "undefined" ? performance.now() : Date.now()),
  after: (ms, run) => void setTimeout(run, ms),
};

/** How long an edge of a question's part must stay in view, without a break, before it counts as seen. */
export const SEEN_AFTER_MS = 500;

/** How long the panel waits for a frame before looking again without one. */
export const LOOK_AGAIN_MS = 100;

type Tone = "blue" | "amber" | "green" | "red" | "grey";

interface ButtonSpec {
  label: string;
  intent: Intent;
  primary?: boolean;
  /** Drawn as a small round button with this icon; the label becomes its accessible name. */
  icon?: IconName;
  /** The shortcut drawn on the button as a key cap. */
  key?: keyof KeyLabels;
}

const EXPAND: ButtonSpec = { label: "Expand", intent: { type: "open" }, icon: "expand", key: "toggle" };
const PAUSE: ButtonSpec = { label: "Pause", intent: { type: "pause" }, key: "pause" };
const STOP: ButtonSpec = { label: "Stop", intent: { type: "stop" }, key: "stop" };
const RESUME: ButtonSpec = { label: "Resume", intent: { type: "resume" }, primary: true, key: "pause" };
const DISMISS: ButtonSpec = { label: "Dismiss", intent: { type: "dismiss" }, icon: "dismiss" };
const RETRY: ButtonSpec = { label: "Retry", intent: { type: "retry" }, key: "rerun" };
const RUN_FOR_REAL: ButtonSpec = { label: "Run it for real", intent: { type: "runForReal" }, primary: true };
const FOLLOW_UP: ButtonSpec = { label: "Follow up", intent: { type: "open" }, key: "toggle" };

const TONES: Record<Phase, Tone> = {
  idle: "blue",
  prompt: "blue",
  thinking: "blue",
  working: "blue",
  guiding: "amber",
  paused: "amber",
  confirm: "amber",
  undone: "amber",
  done: "green",
  failed: "red",
  stopped: "grey",
};

const STATUS: Record<Phase, string> = {
  idle: "",
  prompt: "Ready",
  thinking: "Thinking",
  working: "Working",
  guiding: "Guide",
  paused: "Paused",
  confirm: "Waiting for you",
  undone: "Undone",
  done: "Done",
  failed: "Failed",
  stopped: "Stopped",
};

/** Puts a key cap on a button, changes it, or takes it off; hidden from screen readers, which read the label. */
function setHint(button: HTMLElement, hint: string): void {
  let cap = button.querySelector("kbd");
  if (hint === "") return void cap?.remove();
  if (cap === null) {
    cap = el("kbd", { class: "key-hint", "aria-hidden": "true" });
    button.append(cap);
  }
  setText(cap, hint);
}

const hintOf = (spec: ButtonSpec, labels: KeyLabels): string => (spec.key === undefined ? "" : labels[spec.key]);

function buttonFor(spec: ButtonSpec, emit: Emit, hint: string): HTMLButtonElement {
  const attrs: Record<string, string> = { type: "button", class: spec.primary === true ? "btn primary" : "btn" };
  if (spec.icon !== undefined) attrs["aria-label"] = spec.label;
  const button = el("button", attrs, [spec.icon === undefined ? spec.label : icon(spec.icon)]);
  if (spec.icon !== undefined) button.classList.add("icon");
  setHint(button, hint);
  button.addEventListener("click", () => emit(spec.intent));
  return button;
}

/** A row of buttons that is redrawn only when the buttons or their keys change, never on a tick. */
class ButtonRow {
  readonly node: HTMLElement;
  private shown = "";

  constructor(
    private readonly emit: Emit,
    className: string,
  ) {
    this.node = el("span", { class: className });
  }

  update(specs: ButtonSpec[], labels: KeyLabels): void {
    const key = JSON.stringify(specs.map((spec) => [spec, hintOf(spec, labels)]));
    if (key === this.shown) return;
    this.shown = key;
    this.node.replaceChildren(...specs.map((spec) => buttonFor(spec, this.emit, hintOf(spec, labels))));
  }
}

/** A child that is in the page only while it has something to say, so tests and screen readers see none. */
class Optional {
  constructor(
    private readonly parent: HTMLElement,
    readonly node: HTMLElement,
    private readonly before: () => Node | null,
  ) {}

  update(text: string): void {
    if (text === "") {
      if (this.node.isConnected || this.node.parentNode !== null) this.node.remove();
      return;
    }
    setText(this.node, text);
    if (this.node.parentNode !== this.parent) this.parent.insertBefore(this.node, this.before());
  }
}

const PREVIEW_ALT = "The area the clicks are limited to";
export const PICTURE_MISSING = "No picture of the area could be shown, so this cannot be allowed.";
export const OPEN_TO_REVIEW = "Open the panel to review";
const BRIDGE_LABEL = "Vayun";
const SCREEN_TEXT_LABEL = "Text in the area, as read from your window";
const TARGET_LABEL = "The assistant describes it as";
/** The scroll hint, naming the question's own allow button. */
export const scrollHint = (allow: string, way: "up" | "down" | ""): string =>
  `Scroll${way === "" ? "" : ` ${way}`} to see the whole question; ${allow} appears once you have.`;
export const SHOW_REST = "Show the rest";
/** How much of the last visible page "Show the rest" keeps in view, so the reader does not lose their place. */
const PAGE_OVERLAP = 24;

/** The picture an open question may carry; nothing else ever becomes its `src`. */
function confirmPreview(state: OverlayState): string {
  const confirm = state.phase === "confirm" ? state.confirm : null;
  if (confirm === null || confirm.picture === "missing") return "";
  return isPreviewDataUrl(confirm.preview) ? confirm.preview : "";
}

const fitsOnScreen = (image: HTMLImageElement): boolean =>
  image.naturalWidth > 0 &&
  image.naturalHeight > 0 &&
  image.naturalWidth <= PICTURE_MAX_SIDE &&
  image.naturalHeight <= PICTURE_MAX_SIDE;

/**
 * A question's picture, under the question and never over its buttons. It says whether it could be drawn:
 * only a picture that loaded, at most `PICTURE_MAX_SIDE` pixels each way, counts as shown.
 * It is in the page only while the question is open; once it closes the picture is let go.
 */
class Preview {
  readonly node: HTMLElement;
  /** The picture drawn now, if any. */
  image: HTMLImageElement | null = null;
  private shown = "";

  constructor(
    private readonly parent: HTMLElement,
    private readonly before: () => Node | null,
    private readonly report: (id: string, shown: boolean) => void,
  ) {
    this.node = el("div", { class: "preview" });
  }

  update(source: string, id: string): void {
    if (source === "") {
      this.node.remove();
      this.image?.removeAttribute("src");
      this.image = null;
      this.shown = "";
      return;
    }
    const key = `${id}\n${source}`;
    if (key !== this.shown) {
      this.image?.removeAttribute("src");
      // A new image for each question, so a late answer from an earlier one names that one's id.
      const image = el("img", { alt: PREVIEW_ALT, "data-part": "preview", draggable: "false" });
      // A picture let go of since says nothing: only the one in the page now can be shown.
      image.addEventListener("load", () => this.image === image && this.report(id, fitsOnScreen(image)));
      image.addEventListener("error", () => this.image === image && this.report(id, false));
      image.setAttribute("src", source);
      this.node.replaceChildren(image);
      this.image = image;
      this.shown = key;
    }
    if (this.node.parentNode !== this.parent) this.parent.insertBefore(this.node, this.before());
  }
}

/**
 * Which parts of a picture question have been within the panel's visible scroll area: a part counts once its top
 * edge and its bottom edge have each stayed inside it for `SEEN_AFTER_MS` without a break, at the same time or as the
 * person scrolled, so a part taller than the area counts once it was scrolled through. An edge that leaves the area,
 * or a page that stops being visible, starts the edge's wait again; scrolling that keeps it inside does not. Parts in
 * view together wait together. The question's buttons, which stay at the bottom of the area, cover what is under
 * them. A part, or an area, with no height is not seen.
 */
class SeenParts {
  private id = "";
  private wanted: [AskPart, HTMLElement][] = [];
  private readonly edges = new Map<AskPart, { top: boolean; bottom: boolean }>();
  /** Since when each edge not yet seen has been inside the area without a break. */
  private readonly since = new Map<AskPart, { top: number | null; bottom: number | null }>();
  /** When the next look for an edge's wait to end is due, if one is. */
  private dueAt: number | null = null;
  private waiting = false;
  /** The question whose parts were last looked for on a page that could be seen and was laid out. */
  private looked = "";

  constructor(
    private readonly scroller: HTMLElement,
    private readonly cover: HTMLElement,
    private readonly seeing: Seeing,
    private readonly report: (id: string, part: AskPart) => void,
    private readonly checked: () => void,
  ) {
    scroller.addEventListener("scroll", () => this.check(), { passive: true });
    if (typeof ResizeObserver === "function") {
      // The area, what it holds (steps unfolding, a turn added) and the pinned footer: content can move with no scroll
      // and no change to the area's own size.
      const sizes = new ResizeObserver(() => this.check());
      for (const node of [scroller, cover, ...scroller.children]) sizes.observe(node);
    }
    seeing.onShown?.(() => this.check());
    seeing.onHidden?.(() => this.since.clear());
  }

  /** Watches these parts of the question `id`, those not seen yet; for another question, from the start. */
  watch(id: string, parts: [AskPart, HTMLElement][]): void {
    if (id !== this.id) {
      this.edges.clear();
      this.since.clear();
      this.looked = "";
    }
    this.id = id;
    this.wanted = parts;
    if (id === "" || parts.length === 0 || this.waiting) return;
    this.waiting = true;
    this.seeing.later(() => {
      this.waiting = false;
      this.check();
    });
  }

  /** Looks now: the view moved content (steps folded or unfolded) and a part may have left the area or come in. */
  relook(): void {
    this.check();
  }

  /** The question left the panel: whatever was seen of it counts for nothing. */
  forget(): void {
    this.watch("", []);
  }

  /** True once the parts of the question `id` have been looked for at least once, on a page that could be seen. */
  hasLooked(id: string): boolean {
    return id !== "" && this.looked === id;
  }

  /**
   * The visible band: the scroll area above the footer pinned over its bottom. A footer that covers the whole area
   * leaves no band (null), as does an area with no height.
   */
  private band(): { top: number; bottom: number } | null {
    const area = this.seeing.edges(this.scroller);
    const cover = this.seeing.edges(this.cover);
    const covers = cover.bottom > cover.top && cover.bottom > area.top;
    const bottom = covers ? Math.min(area.bottom, Math.max(area.top, cover.top)) : area.bottom;
    return bottom - area.top > 0 ? { top: area.top, bottom } : null;
  }

  /**
   * How far to scroll, up (negative) or down, to bring the first part not yet seen, in the page's order, towards
   * view: at most one band's height less `overlap`, and within `room` (how far the area can scroll each way).
   * 0 when every part was seen or none can be brought nearer. It only measures: seeing is still `check`'s alone.
   */
  towardUnseen(room: { up: number; down: number }, overlap: number): number {
    const band = this.band();
    if (band === null) return 0;
    const page = Math.max(band.bottom - band.top - overlap, overlap);
    const margin = Math.min(8, (band.bottom - band.top) / 4);
    const parts = this.wanted
      .map(([part, node]) => ({ seen: this.edges.get(part) ?? { top: false, bottom: false }, box: this.seeing.edges(node) }))
      .filter(({ seen, box }) => !(seen.top && seen.bottom) && box.bottom - box.top > 0)
      .sort((a, b) => a.box.top - b.box.top);
    for (const { seen, box } of parts) {
      const missing = [!seen.top ? box.top : null, !seen.bottom ? box.bottom : null].filter((y): y is number => y !== null);
      let delta = 0;
      if (missing.some((y) => y > band.bottom)) {
        // Below: bring its bottom edge in, but not its top edge out if that is not seen yet.
        delta = box.bottom - band.bottom + margin;
        if (!seen.top) delta = Math.min(delta, box.top - band.top - margin);
      } else if (missing.some((y) => y < band.top)) {
        // Above: bring its top edge in, but not its bottom edge out if that is not seen yet.
        delta = box.top - band.top - margin;
        if (!seen.bottom) delta = Math.max(delta, box.bottom - band.bottom + margin);
      }
      const moved = Math.max(-Math.min(page, room.up), Math.min(delta, page, room.down));
      if (Math.abs(moved) >= 1) return moved;
    }
    return 0;
  }

  /**
   * True while every part not yet seen has each of its unseen edges inside the area, only waiting for its time: there
   * is nothing to scroll to.
   */
  onlyWaiting(): boolean {
    const parts = this.wanted.filter(([part]) => {
      const seen = this.edges.get(part);
      return !(seen?.top === true && seen.bottom === true);
    });
    return (
      parts.length > 0 &&
      parts.every(([part]) => {
        const seen = this.edges.get(part) ?? { top: false, bottom: false };
        const since = this.since.get(part) ?? { top: null, bottom: null };
        return (seen.top || since.top !== null) && (seen.bottom || since.bottom !== null);
      })
    );
  }

  private check(): void {
    if (this.id === "" || this.wanted.length === 0) return;
    // Nothing on a page that cannot be seen has been looked at, however it is laid out, and no wait goes on.
    if (this.seeing.hidden?.() === true) {
      this.since.clear();
      return;
    }
    const band = this.band();
    if (band === null) {
      this.since.clear();
      return;
    }
    this.looked = this.id;
    const now = this.seeing.now();
    const inside = (y: number): boolean => y >= band.top - 1 && y <= band.bottom + 1;
    let due: number | null = null;
    /** Whether an edge not yet seen has now stayed inside long enough; starts or ends its wait. */
    const stayed = (edge: number, from: number | null, set: (at: number | null) => void): boolean => {
      if (!inside(edge)) {
        // Gone, at some moment since the last look: when is not known (a scroll event or a timer can come late), so
        // however long ago its wait began, it does not count, and its wait starts again.
        set(null);
        return false;
      }
      const start = from ?? now;
      set(start);
      if (now - start >= SEEN_AFTER_MS) return true;
      due = Math.min(due ?? Infinity, start + SEEN_AFTER_MS);
      return false;
    };
    for (const [part, node] of this.wanted) {
      const { top, bottom: end } = this.seeing.edges(node);
      const seen = this.edges.get(part) ?? { top: false, bottom: false };
      const since = this.since.get(part) ?? { top: null, bottom: null };
      if (end - top <= 0) {
        this.since.delete(part);
        continue;
      }
      if (!seen.top) seen.top = stayed(top, since.top, (at) => (since.top = at));
      if (!seen.bottom) seen.bottom = stayed(end, since.bottom, (at) => (since.bottom = at));
      this.edges.set(part, seen);
      this.since.set(part, since);
      if (seen.top && seen.bottom) this.report(this.id, part);
    }
    this.lookAgainAt(due);
    this.checked();
  }

  /** Looks again when the earliest wait in progress ends, unless a look is already due by then. */
  private lookAgainAt(due: number | null): void {
    if (due === null || (this.dueAt !== null && this.dueAt <= due)) return;
    this.dueAt = due;
    this.seeing.after(Math.max(0, due - this.seeing.now()), () => {
      if (this.dueAt === due) this.dueAt = null;
      this.check();
    });
  }
}

/** A labelled part of a question: who says it, then what is said, always as plain text. */
class AskBlock {
  readonly node: HTMLElement;
  private readonly label: HTMLElement;

  constructor(
    part: string,
    label: string,
    readonly body: HTMLElement,
  ) {
    this.label = el("span", { class: "ask-label" }, [label]);
    this.node = el("div", { class: `ask-block ${part}`, "data-part": part }, [this.label, body]);
  }

  labelShown(shown: boolean): void {
    setShown(this.label, shown);
  }
}

const firstLine = (text: string): string => text.split("\n")[0] ?? "";

function guideMeta(state: OverlayState): string {
  const guide = state.guide;
  if (guide === null) return "";
  return guide.total > 0 ? `Guide · ${guide.n} of ${guide.total}` : `Guide · step ${guide.n}`;
}

function isLastGuide(state: OverlayState): boolean {
  if (state.guide === null) return true;
  return guideComplete(state) && state.guideIndex >= state.guides.length - 1;
}

const guideButton = (state: OverlayState): ButtonSpec => ({
  label: isLastGuide(state) ? "Done" : "Next",
  intent: { type: "guideNext" },
  primary: true,
});

const SKIP: ButtonSpec = { label: "Skip", intent: { type: "answer", allow: false }, key: "skip" };

/** Allow is offered only when the question may be allowed now: a picture question waits for its picture. */
const answerButtons = (state: OverlayState): ButtonSpec[] =>
  canAllow(state)
    ? [{ label: state.confirm?.allow ?? "Allow", intent: { type: "answer", allow: true }, primary: true, key: "allow" }, SKIP]
    : [SKIP];

// ---- task model ----------------------------------------------------------------------------------

/** The realtime models that Settings offers, by how their names begin. */
const BRAIN_LABELS: [string, string][] = [
  ["gemini-", "Streaming · Gemini Live"],
  ["qwen3.8-omni", "Qwen Omni · realtime"],
];

/**
 * The small label of the model a task asks, so the person can tell a realtime model from their configured one: the
 * mode's name, or the model's own (the part after its maker), with the whole name on hover. Empty until the bridge says.
 */
export function taskModelLabel(state: Pick<OverlayState, "taskModel">): { text: string; title: string } {
  const chosen = state.taskModel;
  if (chosen === null) return { text: "", title: "" };
  const name = chosen.model.split("/").pop() ?? chosen.model;
  if (!chosen.brain) return { text: name, title: chosen.model };
  const label = BRAIN_LABELS.find(([start]) => name.startsWith(start))?.[1] ?? name;
  return { text: label, title: `${chosen.model}: a realtime model decides each step` };
}

// ---- cloud voice -------------------------------------------------------------------------------

export const CLOUD_ON = "Cloud voice on";
const NOT_LISTENING = "Not listening";
const NOT_LISTENING_WHY = "Voice is not listening while this task runs. Expand the bar to type a change.";

/** What voice could not pass on, first on the open panel's line; the pill has it as its title. */
const lostWords = (state: OverlayState): string => state.voiceAlert && `${alertText(state.voiceAlert)}. `;

/** The active destination and the provider's cost or budget reservation. */
export function cloudLine(state: OverlayState): string {
  const { liveVoice } = state;
  if (liveVoice.opening) return `Starting cloud voice with ${makerOf(liveVoice.opening)}.`;
  if (!liveVoice.on) return liveVoice.note;
  if (liveVoice.provider === "gpt-live") {
    const status = state.sharing.kind !== "all" ? "Turning off cloud voice for Private mode."
      : !liveVoice.listening ? "Waiting for microphone access."
      : liveVoice.connected ? "OpenAI receives all microphone audio."
      : `Microphone on. ${liveVoice.note || "Connecting to OpenAI…"}`;
    const budget = liveVoice.spentUsd > 0 ? ` $${liveVoice.spentUsd.toFixed(2)} reserved in your voice budget.` : "";
    return `GPT-Live · ${status}${budget}`;
  }
  if (!liveVoice.listening) return liveVoice.note || "Please wait for microphone access. Allow it in System Settings if prompted.";
  const spent = `$${liveVoice.spentUsd.toFixed(2)} so far`;
  const { provider = "gemini", note } = liveVoice;
  const { maker, keyName } = CLOUD_SOURCES[provider];
  return `${lostWords(state)}${CLOUD_ON}: your microphone is on. Speech goes to ${maker}, billed to your ${keyName} key, ${spent}.${note && ` ${note}`}`;
}

const cloudBadge = (): HTMLElement => el("span", { class: "cloud-badge", "data-part": "cloud-badge" }, [CLOUD_ON]);

const ACTIVITY: Record<VoiceState, string> = {
  listening: "Listening",
  hearing: "Hearing you",
  thinking: "Heard you",
  speaking: "Speaking",
};

/** `short`: on the pill, the badge leaves the room to the step's title. */
function badgeText({ provider, activity }: LiveVoice, short: boolean): string {
  if (provider === "gpt-live") return "OpenAI · live mic";
  if (activity === undefined) return CLOUD_ON;
  return short ? ACTIVITY[activity.state] : `Cloud voice: ${ACTIVITY[activity.state].toLowerCase()}`;
}

function updateBadge(badge: HTMLElement, { liveVoice, phase }: OverlayState, short: boolean): void {
  const { activity } = liveVoice;
  setAttr(badge, "title", CLOUD_ON);
  setAttr(badge, "data-voice", liveVoice.listening && activity ? activity.state : null);
  setText(badge, liveVoice.listening ? badgeText(liveVoice, short) : "Starting voice…");
  setShown(badge, phase !== "stopped" && (liveVoice.on || liveVoice.opening === "gpt-live"));
}

/** Where the pill has room for it: never beside a pause reason, a question or the click-through notice. */
const saysNotListening = (state: OverlayState): boolean =>
  (state.phase === "thinking" || state.phase === "working") && state.hands === null && state.handsNotice === "" && !voiceActive(state);

function updatePillBadge(badge: HTMLElement, state: OverlayState): void {
  if (!saysNotListening(state)) return updateBadge(badge, state, true);
  setAttr(badge, "title", NOT_LISTENING_WHY);
  setAttr(badge, "data-voice", "off");
  setText(badge, NOT_LISTENING);
  setShown(badge, true);
}

// ---- the pill ---------------------------------------------------------------------------------

// The reasons of the bridge's own voice holds, word for word (arbiter.py).
export const SPEAKING_HOLD = "Holding…";
export const VOICE_PAUSE = "Paused by voice";

const WORDS_SHOWN = 32; // the newest characters of a sentence being said: what fits beside the buttons

const newestWords = (text: string): string => (text.length > WORDS_SHOWN ? `…${text.slice(-WORDS_SHOWN).trimStart()}` : text);

/** The sentence being said so far; "" when none is, or no word was heard yet. */
const wordsSaid = ({ liveVoice: { activity } }: OverlayState): string => (activity?.state === "hearing" ? heardWords(activity.text) : "");

/** A line about the work gives way to the words being said: a task may start on a sentence's first words. */
const orWordsSaid = (state: OverlayState, title: string): string =>
  wordsSaid(state) === "" ? title : `“${newestWords(wordsSaid(state))}”`;

/** What the agent was last asked, on one line: the newest change, unless it was given back, else the request. */
function lastAsked({ request, steering, instructions }: OverlayState): string {
  const change = steering?.state === "not_taken" ? instructions.at(-1) : steering;
  return inSentenceCase(change?.text ?? request).replace(/\s+/g, " ").trim();
}

const thinkingLine = (state: OverlayState): string => ["Thinking", lastAsked(state)].filter(Boolean).join(": ");

/** Why the task is paused. A hold by voice shows the words being heard, and then how to go on. */
function pausedLine(state: OverlayState): string {
  const { message, liveVoice: { activity } } = state;
  if (message === SPEAKING_HOLD) return orWordsSaid(state, message);
  // Until the sentence is decided, neither way to go on is certain.
  if (message !== VOICE_PAUSE || activity === undefined || activity.state === "thinking") return message;
  return orWordsSaid(state, activity.resumes ? "Paused. Say “continue” or press Resume" : "Paused. Repeat your change, or Resume");
}

interface PillLine {
  title: string;
  meta: string;
  tag: string;
  buttons: ButtonSpec[];
}

/** Which app the running task shares, when Private mode limits it to one. */
function sharingLabel(state: OverlayState): string {
  return state.shared === null || !isRunning(state.phase) ? "" : `Sharing: ${state.shared}`;
}

/** The pill's tag names the shared app unless the line has a tag of its own. */
function withSharing(line: PillLine, state: OverlayState): PillLine {
  return line.tag === "" ? { ...line, tag: sharingLabel(state) } : line;
}

function pillLine(state: OverlayState): PillLine {
  const line = phaseLine(state);
  // A failed restore is shown over everything, the bar may not take clicks; but a question keeps its title, the
  // notice going under it.
  if (state.handsNotice !== "") {
    return state.phase === "confirm" ? { ...line, meta: state.handsNotice } : { ...line, title: state.handsNotice, meta: "" };
  }
  // The pill cannot be clicked while the bar lets clicks through: it offers no buttons, only the stop key.
  if (state.hands !== null) return { title: HANDS_BUSY, meta: alertText(state.voiceAlert), tag: "", buttons: [] };
  // What voice could not pass on stays in sight for a few seconds; the line keeps its buttons (Resume, Stop).
  if (state.voiceAlert !== "") {
    return state.phase === "confirm" ? { ...line, meta: alertText(state.voiceAlert) } : { ...line, title: alertText(state.voiceAlert), meta: "" };
  }
  return line;
}

function phaseLine(state: OverlayState): PillLine {
  const meta = state.step === null ? "" : stepMeta(state.step.n, state.elapsedMs);
  switch (state.phase) {
    case "idle":
    case "prompt":
    case "thinking":
      return { title: orWordsSaid(state, thinkingLine(state)), meta: "", tag: "", buttons: [EXPAND, STOP] };
    case "working":
      return {
        title: orWordsSaid(state, state.step?.title ?? "Working"),
        meta,
        tag: state.step?.dry === true ? "Dry run" : "",
        buttons: [EXPAND, PAUSE, STOP],
      };
    case "guiding":
      return { title: state.guide?.title ?? "", meta: guideMeta(state), tag: "", buttons: [guideButton(state), STOP] };
    case "paused":
      return { title: pausedLine(state), meta: "", tag: "", buttons: state.resumable ? [EXPAND, RESUME, STOP] : [EXPAND, STOP] };
    case "confirm":
      if (state.confirm !== null && needsPanelReview(state.confirm)) {
        return { title: OPEN_TO_REVIEW, meta: "", tag: "", buttons: [EXPAND, SKIP] };
      }
      return { title: state.confirm?.question ?? "", meta: "", tag: "", buttons: answerButtons(state) };
    case "undone":
      return { title: state.message, meta: "Undone", tag: "", buttons: [EXPAND, STOP] };
    case "done":
      return { title: firstLine(state.message), meta: "", tag: "", buttons: [FOLLOW_UP, DISMISS] };
    case "failed":
      return { title: firstLine(state.message), meta: state.detail, tag: "", buttons: failedButtons(state) };
    case "stopped":
      return { title: state.message, meta: "", tag: "", buttons: stoppedButtons(state) };
  }
}

/** Private mode fails a request before any task starts: there is nothing to follow up. */
const failedButtons = (state: OverlayState): ButtonSpec[] => [RETRY, state.task === null ? EXPAND : FOLLOW_UP, DISMISS];

/** Another agent's stopped task keeps no turns, so only the person's own can be followed up. */
const stoppedButtons = (state: OverlayState): ButtonSpec[] => (state.turns.length > 0 ? [FOLLOW_UP, DISMISS] : [DISMISS]);

const ENDED: readonly Phase[] = ["done", "failed", "stopped"];

/** How the task ended, on the node that shows it, and whether it just did: the stylesheet colours it from these. */
function markOutcome(node: Element, state: OverlayState): void {
  const ended = ENDED.includes(state.phase);
  setAttr(node, "data-outcome", ended ? state.phase : null);
  setAttr(node, "data-fresh", ended && state.fresh ? "true" : null);
}

function resultButtons(state: OverlayState, portable: boolean): ButtonSpec[] {
  if (state.phase === "failed") return [RETRY, DISMISS];
  if (!portable && canRunForReal(state)) return [RUN_FOR_REAL, DISMISS];
  return ENDED.includes(state.phase) ? [DISMISS] : [];
}

const demoBadge = (): HTMLElement => el("span", { class: "demo-badge", "data-part": "offline-demo" }, ["Offline demo"]);

/** One steady line at a fixed width: it is built once and only its words change. */
class Pill {
  readonly node: HTMLElement;
  private readonly row: HTMLElement;
  private readonly dot: HTMLElement;
  private readonly title: HTMLElement;
  private readonly tag: Optional;
  private readonly meta: Optional;
  private readonly buttons: ButtonRow;
  private readonly cloud: HTMLElement;

  constructor(emit: Emit, private readonly portable: boolean) {
    this.cloud = portable ? demoBadge() : cloudBadge();
    this.cloud.setAttribute("role", "status");
    this.dot = el("span", { class: "dot" });
    this.title = el("span", { class: "title", "data-part": "title" });
    this.buttons = new ButtonRow(emit, "actions");
    const grip = el("span", { class: "grip", "aria-hidden": "true" });
    this.row = el("div", { class: "pill-row" }, [grip, this.cloud, this.dot, this.title, this.buttons.node]);
    this.tag = new Optional(this.row, el("span", { class: "tag", "data-part": "tag" }), () => this.title);
    this.meta = new Optional(this.row, el("span", { class: "meta", "data-part": "meta" }), () => this.buttons.node);
    this.node = el("div", { class: "glass pill", "data-part": "pill", role: "status" }, [this.row]);
  }

  /** The pill never has the keyboard, so it shows only the keys that work from any app. */
  update(state: OverlayState, labels: KeyLabels): void {
    const line = withSharing(pillLine(state), state);
    if (!this.portable) updatePillBadge(this.cloud, state);
    // Words change several times a second: a screen reader hears the badge, not every word back.
    setAttr(this.node, "aria-live", wordsSaid(state) === "" ? null : "off");
    setAttr(this.dot, "data-tone", TONES[state.phase]);
    markOutcome(this.node, state);
    setText(this.title, line.title);
    setAttr(this.title, "title", line.title);
    this.tag.update(line.tag);
    this.meta.update(line.meta);
    this.buttons.update(line.buttons, { ...NO_KEY_LABELS, toggle: labels.toggle, stop: labels.stop });
  }
}

// ---- the panel --------------------------------------------------------------------------------

/** What the panel says of the last new instruction typed while the task works. */
export function steerNote(state: OverlayState): string {
  const { steering } = state;
  if (steering?.state === "ended") return "The task ended before your change reached it. Press Enter to send it as a follow-up.";
  if (steering === null || !isRunning(state.phase)) return "";
  switch (steering.state) {
    case "sending":
      return "Sending your change…";
    case "taken":
      return state.phase === "paused"
        ? "Got it. The agent reads this once it goes on."
        : "Got it. The agent changes course before its next step.";
    case "read":
      return "The agent has your change.";
    case "not_taken":
      return "The agent didn't take this change: it can't change course while it works, or it was finishing. Your words are back in the box: stop the task and run them, or send them once it ends.";
  }
}

function placeholder(state: OverlayState, voice: boolean, listening: boolean): string {
  if (isRunning(state.phase)) return takesSteering(state) ? "Change course: type and press Enter" : "Working…";
  if (state.phase !== "prompt" || state.turns.length > 0) return listening ? "Say or type a follow-up" : "Follow up";
  if (!voice) return "Type what to do (voice is not available here)";
  if (!state.micOn) return "Type what to do (mic is off, click the mic to turn it on)";
  return listening ? "Say or type what to do" : "Type what to do";
}

/** The key that starts dictation: the mic's own reaches only a panel with the keyboard. */
function pressToTalk(state: OverlayState, labels: KeyLabels): string {
  const key = state.focused ? labels.mic : labels.toggle;
  return key === "" ? "" : ` or press ${key}`;
}

/** Whether dictation listens now and, when it does not, how to talk; "" while something else has the microphone. */
function dictationLine(state: OverlayState, voice: VoiceInfo, labels: KeyLabels): string {
  const { name = "dictation" } = voice;
  if (!takesRequest(state.phase) || !voice.available || blocksDictation(state.liveVoice)) return "";
  if (!state.micOn) return "Not listening. The mic is off.";
  if (state.typed) return "Not listening while the box has text you typed.";
  if (awaitsInvite(state)) return `Not listening. Click the mic${pressToTalk(state, labels)} to talk.`;
  return `Listening${state.task === null ? "" : " for a follow-up"} with ${name}.`;
}

/**
 * Listening that stopped on its own says why, where the person is looking; so does a spoken task held back because it
 * is short. Otherwise the line says who listens, and so it does once a click on the mic would start dictation again.
 */
function voiceLine(state: OverlayState, voice: VoiceInfo, labels: KeyLabels): string {
  if (isRunning(state.phase))
    return voice.available && state.micOn && !blocksDictation(state.liveVoice) ? "Not listening while the task runs." : "";
  const line = dictationLine(state, voice, labels);
  return awaitsInvite(state) && line !== "" ? line : (voice.stopped ?? voice.held ?? line);
}

interface StepLine {
  title: string;
  dry: boolean;
  /** Which step this is; `null` for a new instruction the agent read. */
  step: number | null;
}

/** The steps, with each new instruction the agent read after the steps that came before it. */
export function stepLines(state: OverlayState): StepLine[] {
  const lines: StepLine[] = [];
  const read = state.instructions.filter((given) => given.after !== null);
  const instructionsAfter = (count: number): void => {
    for (const given of read) if (given.after === count) lines.push({ title: `New instruction: ${inSentenceCase(given.text)}`, dry: false, step: null });
  };
  instructionsAfter(0);
  state.steps.forEach((step, i) => {
    lines.push({ title: step.title, dry: step.dry, step: i });
    instructionsAfter(i + 1);
  });
  return lines;
}

/** What the empty input says while Cloud voice is on or starting. */
function cloudPlaceholder({ liveVoice, voiceSound }: OverlayState): string {
  if (!liveVoice.listening)
    return liveVoice.opening === "gpt-live" ? "Wait for GPT-Live to connect or type" : "Wait for the microphone or type";
  if (liveVoice.provider === "gpt-live")
    return liveVoice.connected ? "Talk to GPT-Live. Type to control the desktop." : "Wait for GPT-Live to connect";
  if (liveVoice.activity?.state === "hearing" && liveVoice.activity.text !== "") return heardWords(liveVoice.activity.text);
  return voiceSound ? "Speak or type. Speak over a reply to interrupt." : "Speak or type. Replies are muted.";
}

/** The whole task: the input on top, then the conversation so far, the steps and the answer. */
class Panel {
  readonly node: HTMLElement;
  private readonly dot: HTMLElement;
  private readonly status: HTMLElement;
  /** Buttons built once, whose key caps follow the bindings. */
  private readonly hinted: [HTMLElement, keyof KeyLabels][] = [];
  private readonly input: HTMLTextAreaElement;
  private readonly mic: HTMLButtonElement;
  private readonly badge = cloudBadge();
  private readonly sound: HTMLButtonElement;
  private readonly historyButton: HTMLButtonElement;
  private readonly voiceButton: HTMLButtonElement;
  private readonly voiceDrawer: VoiceDrawer | null;
  private readonly historyDrawer: HistoryDrawer | null;
  private readonly cloudStatus: HTMLElement;
  private readonly cloudNote: HTMLElement;
  private readonly cloudOff: HTMLButtonElement;
  private readonly cloudNext: HTMLElement;
  private readonly cloudNextText: HTMLElement;
  private readonly run: HTMLButtonElement;
  private readonly modes = new Map<OverlayMode, HTMLButtonElement>();
  private readonly modeHint: HTMLElement;
  private readonly voiceNote: HTMLElement;
  private readonly steerNote: HTMLElement;
  private readonly requestNote: HTMLElement;
  private readonly turns: HTMLOListElement;
  private readonly now: HTMLElement;
  private readonly request: HTMLElement;
  private readonly elapsed: HTMLElement;
  private readonly model: HTMLElement;
  private readonly sharing: HTMLElement;
  private readonly nowButtons: ButtonRow;
  private readonly steps: HTMLOListElement;
  private readonly ask: HTMLElement;
  private readonly question: HTMLElement;
  private readonly questionBlock: AskBlock;
  private readonly askPreview: Preview;
  private readonly pictureMissing: HTMLElement;
  private readonly screenText: AskBlock;
  private readonly target: AskBlock;
  private readonly askButtons: ButtonRow;
  /** The question's footer, pinned at the bottom of the panel body: the scroll hint over the answer buttons. */
  private readonly askFoot: HTMLElement;
  private readonly scrollHint: HTMLElement;
  private readonly scrollHintText: HTMLElement;
  /**
   * What a screen reader is told about scrolling: a live region that stays in the footer, so the hint coming and going
   * with the same words (a part only waiting in view, then leaving) is not said again; only new words are.
   */
  private readonly scrollHintSaid: HTMLElement;
  /** The question the words in `scrollHintSaid` are about. */
  private scrollHintSaidFor = "";
  /**
   * The question whose Show the rest had the keyboard focus when its hint went for a while: it gets the focus back when
   * the hint comes back for that same question, never for another.
   */
  private showRestFocusLentFor = "";
  private readonly showRest: HTMLButtonElement;
  private readonly body: HTMLElement;
  private readonly seenParts: SeenParts;
  /** The requests in the history the person unfolded while this question is open. */
  private readonly unfolded = new Set<number>();
  /** Each history row's "Show all", in the page only while its request is cut off or unfolded. */
  private readonly more: HTMLButtonElement[] = [];
  private unfoldedFor = "";
  /** "Show all steps" under the last step while a question is open, and the question it was unfolded for. */
  private readonly stepsMore: HTMLButtonElement;
  private stepsUnfoldedFor = "";
  private last: OverlayState | null = null;
  private readonly result: HTMLElement;
  private readonly answer: HTMLElement;
  private readonly detail: HTMLElement;
  private readonly resultButtons: ButtonRow;
  private shownTurns = -1;

  constructor(
    emit: Emit,
    private readonly voice: VoiceInfo,
    readHistory: ReadHistory,
    private readonly seeing: Seeing,
    private readonly portable: boolean,
  ) {
    this.dot = el("span", { class: "dot" });
    this.status = el("span", { class: "status", "data-part": "status" });
    const headButton = (spec: ButtonSpec & { key: keyof KeyLabels }): HTMLButtonElement => {
      const button = buttonFor(spec, emit, "");
      this.hinted.push([button, spec.key]);
      return button;
    };
    this.historyButton = headButton({ label: "History", intent: { type: "toggleDrawer", drawer: "history" }, key: "history" });
    this.sound = el("button", { type: "button", class: "btn icon sound", "data-part": "voice-sound" }, [icon("sound"), icon("muted")]);
    this.sound.addEventListener("click", () => emit({ type: "toggleVoiceSound" }));
    const head = el("div", { class: "panel-head" }, [
      this.dot,
      this.status,
      ...(portable ? [demoBadge(), el("span", { class: "demo-note" }, ["Every request simulates the same file export."])] : [this.badge, this.sound]),
      el("span", { class: "gap" }),
      ...(portable ? [] : [
        this.historyButton,
        headButton({ label: "Settings", intent: { type: "openPane", pane: "models" }, key: "settings" }),
      ]),
      headButton({ label: "Collapse", intent: { type: "close" }, icon: "collapse", key: "toggle" }),
    ]);

    this.input = el("textarea", { class: "field", rows: "1", "aria-label": "What to do", "data-part": "input", autocomplete: "off", spellcheck: "false" });
    const submit = (): void => {
      if (portable) {
        if (this.input.disabled) return;
        this.input.setCustomValidity(demoInputError(this.input.value));
        if (!this.input.reportValidity()) return;
      }
      emit({ type: "submit", text: this.input.value });
    };
    this.requestNote = el("p", { class: "voice-note", "data-part": "request-note", role: "status" });
    this.input.addEventListener("input", () => {
      if (portable) this.input.setCustomValidity("");
      emit({ type: "typed", text: this.input.value });
      this.fitInput();
    });
    this.input.addEventListener("keydown", (event) => {
      // An input method uses Enter to choose its words; WebKit marks that key only by its code.
      const composing = event.isComposing || event.keyCode === 229;
      if (event.key === "Enter" && !event.shiftKey && !composing) {
        event.preventDefault();
        submit();
      }
      if (event.key === "Escape") emit({ type: "close" });
    });
    this.mic = el("button", { type: "button", class: "btn icon mic", "aria-label": "Microphone" }, [icon("mic")]);
    this.mic.addEventListener("click", () => this.pressMic(emit));
    this.hinted.push([this.mic, "mic"]);
    this.voiceNote = el("p", { class: "voice-note", "data-part": "voice-note", role: "status" });
    this.steerNote = el("p", { class: "voice-note", "data-part": "steer-note", role: "status" });
    this.voiceDrawer = portable ? null : new VoiceDrawer(emit, voice);
    this.voiceButton = el("button", { type: "button", class: "btn voice-button" }, ["Voice", icon("expand")]);
    this.voiceButton.addEventListener("click", () => emit({ type: "toggleDrawer", drawer: "voice" }));
    this.historyDrawer = portable ? null : new HistoryDrawer(readHistory, (text) => {
      emit({ type: "reuse", text });
      this.focus();
    });
    this.cloudNote = el("p", { class: "cloud-note", "data-part": "cloud-note", role: "status" });
    this.cloudOff = el("button", { type: "button", class: "btn cloud-off", "data-part": "cloud-off" });
    this.cloudOff.addEventListener("click", () => emit({ type: "toggleLiveVoice" }));
    this.cloudStatus = el("div", { class: "cloud-status", "data-part": "cloud-status" }, [this.cloudNote, this.cloudOff]);
    this.cloudNextText = el("span", { class: "cloud-next-text", "data-part": "cloud-next-text" });
    const cancelNext = el("button", { type: "button", class: "cloud-next-cancel", "data-part": "cloud-next-cancel", "aria-label": "Cancel next request", title: "Cancel next request" }, ["×"]);
    cancelNext.addEventListener("click", () => emit({ type: "cancelVoiceQueue" }));
    this.cloudNext = el("p", { class: "cloud-note cloud-next", "data-part": "cloud-next" }, [this.cloudNextText, cancelNext]);
    this.run = el("button", { type: "button", class: "btn primary run", "data-part": "run" }, ["Run"]);
    this.run.addEventListener("click", submit);
    const segments = (portable ? DEMO_MODES : MODES).map(({ mode, label, hint, more, key }) => {
      const button = el("button", { type: "button", class: "segment", title: more === undefined ? hint : `${hint} ${more}` }, [label]);
      button.addEventListener("click", () => emit({ type: "setMode", mode }));
      this.modes.set(mode, button);
      this.hinted.push([button, key]);
      return button;
    });
    this.modeHint = el("p", { class: "mode-hint", "data-part": "mode-hint" });

    this.turns = el("ol", { class: "turns", "data-part": "turns" });
    this.request = el("span", { class: "request", "data-part": "request" });
    this.elapsed = el("span", { class: "elapsed", "data-part": "elapsed" });
    this.sharing = el("span", { class: "tag", "data-part": "sharing" });
    this.model = el("span", { class: "tag model-tag", "data-part": "task-model" });
    this.nowButtons = new ButtonRow(emit, "actions");
    this.steps = el("ol", { class: "steps", "data-part": "steps" });
    this.stepsMore = el("button", { type: "button", class: "turn-more steps-more", "data-part": "steps-more", "aria-expanded": "false" });
    this.stepsMore.addEventListener("click", () => {
      const id = this.last?.phase === "confirm" ? (this.last.confirm?.id ?? "") : "";
      this.stepsUnfoldedFor = this.stepsUnfoldedFor === id ? "" : id;
      if (this.last !== null) this.updateSteps(this.last, isRunning(this.last.phase));
      this.seenParts.relook();
    });
    // Focusable only from code: where the keyboard focus goes when Show the rest goes, never an answer button.
    this.question = el("p", { class: "question", "data-part": "question", tabindex: "-1" });
    this.questionBlock = new AskBlock("question-block", BRIDGE_LABEL, this.question);
    this.pictureMissing = el("p", { class: "picture-missing", "data-part": "picture-missing", role: "alert" }, [PICTURE_MISSING]);
    this.screenText = new AskBlock("screen-text", SCREEN_TEXT_LABEL, el("ul", { class: "screen-lines" }));
    this.target = new AskBlock("target", TARGET_LABEL, el("p", { class: "target-text" }));
    this.askButtons = new ButtonRow(emit, "actions");
    // "Show the rest" only scrolls: it sits in the hint's own line, above the answer buttons and at the opposite
    // end from where Allow appears, and the line goes when Allow comes, so pressing it again never lands on Allow.
    this.showRest = el("button", { type: "button", class: "btn show-rest", "data-part": "show-rest" }, [SHOW_REST]);
    this.showRest.addEventListener("click", () => this.showUnseen());
    // The visible words are hidden from screen readers, which hear them from `scrollHintSaid` instead.
    this.scrollHintText = el("span", { class: "scroll-hint-text", "aria-hidden": "true" });
    this.scrollHint = el("div", { class: "scroll-hint", "data-part": "scroll-hint" }, [this.scrollHintText, this.showRest]);
    this.scrollHintSaid = el("p", { class: "sr-only", "data-part": "scroll-hint-said", role: "status" });
    this.askFoot = el("div", { class: "ask-foot", "data-part": "ask-foot" }, [this.askButtons.node, this.scrollHintSaid]);
    this.ask = el("div", { class: "ask", "data-part": "ask" }, [
      this.questionBlock.node,
      this.pictureMissing,
      this.screenText.node,
      this.target.node,
      this.askFoot,
    ]);
    this.askPreview = new Preview(this.ask, () => this.pictureMissing, (id, shown) => emit({ type: "picture", id, shown }));
    this.answer = el("p", { class: "answer", "data-part": "answer" });
    this.detail = el("p", { class: "detail", "data-part": "detail" });
    this.resultButtons = new ButtonRow(emit, "actions");
    this.result = el("div", { class: "result" }, [this.answer, this.detail, this.resultButtons.node]);
    this.now = el("section", { class: "now", "data-part": "now" }, [
      el("div", { class: "now-head" }, [this.request, this.sharing, this.model, this.elapsed, this.nowButtons.node]),
      this.steps,
      this.stepsMore,
      this.ask,
      this.result,
    ]);
    const body = el("div", { class: "panel-body", "data-part": "panel-body" }, [this.turns, this.now]);
    this.body = body;
    this.seenParts = new SeenParts(
      body,
      this.askFoot,
      seeing,
      (id, part) => emit({ type: "seen", id, part }),
      () => this.updateScrollHint(),
    );
    body.addEventListener("scroll", () => this.updateScrollHint(), { passive: true });

    this.node = el("div", { class: "glass panel", "data-part": "panel" }, [
      head,
      this.input,
      el("div", { class: "tools" }, [
        el("div", { class: "modes", role: "group", "aria-label": "Mode" }, segments),
        el("div", { class: "tools-end" }, portable ? [this.run] : [this.mic, this.voiceButton, this.run]),
      ]),
      this.modeHint,
      ...(this.voiceDrawer && this.historyDrawer ? [
        this.cloudStatus,
        this.cloudNext,
        this.requestNote,
        this.voiceNote,
        this.steerNote,
        this.voiceDrawer.node,
        this.historyDrawer.node,
      ] : []),
      body,
    ]);
  }

  update(state: OverlayState, labels: KeyLabels): void {
    setAttr(this.dot, "data-tone", TONES[state.phase]);
    setText(this.status, STATUS[state.phase]);
    // A mic that cannot listen carries no key cap.
    for (const [button, key] of this.hinted) setHint(button, button === this.mic && !this.voice.available ? "" : labels[key]);
    this.last = state;
    this.updateInput(state, labels);
    if (!this.portable) {
      this.updateCloudStatus(state);
      this.updateDrawers(state);
    }
    this.updateTurns(state);
    this.updateNow(state, labels);
  }

  focus(): void {
    this.input.focus();
  }

  private setInput(text: string): void {
    this.input.value = text;
    this.fitInput();
  }

  /** As tall as its text; the stylesheet says where it stops growing and scrolls. */
  private fitInput(): void {
    this.input.style.height = "auto";
    this.input.style.height = `${this.input.scrollHeight}px`;
  }

  /** Lets go of a question's picture while the panel is not on screen. */
  dropPreview(): void {
    this.askPreview.update("", "");
    this.seenParts.forget();
  }

  /** The panel is reused across tasks. Release its rows only when the task is dismissed. */
  dropSteps(): void {
    if (this.steps.firstChild !== null) this.steps.replaceChildren();
  }

  resetCloudPermissions(): void {
    this.voiceDrawer?.reset();
  }

  private updateModes(state: OverlayState, steers: boolean): void {
    for (const [mode, button] of this.modes) {
      setAttr(button, "aria-pressed", String(mode === state.mode));
      button.disabled = isRunning(state.phase);
    }
    const demo = this.portable && DEMO_MODES.find(({ mode }) => mode === state.mode);
    const { hint, run } = demo || modeInfo(state.mode);
    setText(this.modeHint, hint);
    setText(this.run, steers ? "Change" : run);
  }

  private updateDrawers(state: OverlayState): void {
    const asking = state.phase === "confirm";
    for (const [button, drawer] of [[this.voiceButton, "voice"], [this.historyButton, "history"]] as const) {
      setAttr(button, "aria-expanded", String(state.drawer === drawer));
      button.disabled = asking;
    }
    setAttr(this.voiceButton, "data-on", String(state.liveVoice.on));
    this.voiceDrawer?.update(state);
    this.historyDrawer?.update(state.drawer === "history", isRunning(state.phase));
  }

  /** Stays in sight whichever drawer is open: where speech goes, and one click to stop it. */
  private updateCloudStatus(state: OverlayState): void {
    updateBadge(this.badge, state, false);
    const voiceSound = state.voiceSound ? "Mute spoken replies" : "Turn spoken replies on";
    setAttr(this.sound, "aria-label", voiceSound);
    setAttr(this.sound, "title", voiceSound);
    setAttr(this.sound, "data-muted", String(!state.voiceSound));
    setShown(this.sound, voiceActive(state));
    const unsaved = state.unsaved && `Your choice was not saved: ${state.unsaved}`;
    const line = [cloudLine(state), unsaved].filter((part) => part !== "").join(" ");
    setText(this.cloudNote, line);
    setAttr(this.cloudNote, "data-on", String(state.liveVoice.on));
    setText(this.cloudOff, state.liveVoice.opening === undefined ? "Turn off" : "Cancel");
    setShown(this.cloudOff, voiceActive(state));
    setShown(this.cloudStatus, line !== "");
    const next = state.liveVoice.on ? state.voiceNext : null;
    setText(this.cloudNextText, next === null ? "" : `Next: ${inSentenceCase(next.text)}${next.count > 1 ? ` (+${next.count - 1})` : ""}`);
    setShown(this.cloudNext, next !== null);
  }

  private updateInput(state: OverlayState, labels: KeyLabels): void {
    const takes = takesRequest(state.phase);
    const steers = !this.portable && takesSteering(state);
    const typing = takes || steers;
    if (this.input.disabled === typing) this.input.disabled = !typing;
    if (this.run.disabled === typing) this.run.disabled = !typing;
    this.updateModes(state, steers);
    if (this.input.value !== state.draft) this.setInput(state.draft);
    if (this.portable) {
      setAttr(this.input, "placeholder", takes ? "Try “Export my report”" : "Demo in progress");
      return;
    }
    this.updateSteering(state);
    const long = tooLong(state, state.draft);
    setText(this.requestNote, long);
    setShown(this.requestNote, long !== "");
    const cloud = blocksDictation(state.liveVoice);
    const voice = this.voice.available && !cloud;
    setAttr(this.input, "placeholder", cloud ? cloudPlaceholder(state) : placeholder(state, voice, this.dictates(state)));
    this.updateMic(state, cloud);
    const note = voiceLine(state, this.voice, labels);
    setText(this.voiceNote, note);
    setShown(this.voiceNote, note !== "");
  }

  private pressMic(emit: Emit): void {
    const intent = this.last && micIntent(this.last);
    if (intent) emit(intent);
  }

  private dictates(state: OverlayState): boolean {
    return this.voice.available && !this.voice.stopped && takesDictation(state);
  }

  /** The mic is lit only while dictation listens. */
  private updateMic(state: OverlayState, cloud: boolean): void {
    const voice = this.voice.available && !cloud;
    const usable = voice && takesRequest(state.phase);
    if (this.mic.disabled === usable) this.mic.disabled = !usable;
    const why = cloud ? "Turn off Cloud voice to use local dictation"
      : !voice ? (this.voice.reason || VOICE_UNAVAILABLE)
      : usable ? null : "Dictation waits until the task ends";
    setAttr(this.mic, "title", why);
    setAttr(this.mic, "aria-pressed", String(this.dictates(state)));
  }

  private updateSteering(state: OverlayState): void {
    const note = steerNote(state);
    setText(this.steerNote, note);
    setShown(this.steerNote, note !== "");
  }

  private updateTurns(state: OverlayState): void {
    setShown(this.turns, state.turns.length > 0);
    if (state.turns.length !== this.shownTurns) {
      this.shownTurns = state.turns.length;
      this.turns.replaceChildren(
        ...state.turns.map((turn, i) => {
          const more = el("button", { type: "button", class: "turn-more", "data-part": "turn-more", "aria-expanded": "false" }, [
            "Show all",
          ]);
          more.addEventListener("click", () => {
            if (this.unfolded.has(i)) this.unfolded.delete(i);
            else this.unfolded.add(i);
            if (this.last !== null) this.foldTurns(this.last);
            this.seenParts.relook();
          });
          this.more[i] = more;
          return el("li", {}, [
            el("span", { class: "turn-request", "data-part": "turn-request" }, [inSentenceCase(turn.request)]),
            el("span", { class: "turn-summary" }, [turn.summary]),
          ]);
        }),
      );
      this.more.length = state.turns.length;
    }
    this.foldTurns(state);
  }

  /**
   * While a question is open, each request in the history is folded to two lines, so the question below stays near
   * the top; a "Show all" under a request that does not fit unfolds it. The question itself is never folded.
   */
  private foldTurns(state: OverlayState): void {
    const asking = state.phase === "confirm" && state.confirm !== null;
    const id = asking ? (state.confirm?.id ?? "") : "";
    if (id !== this.unfoldedFor) {
      this.unfolded.clear();
      this.unfoldedFor = id;
    }
    let measure = false;
    [...this.turns.children].forEach((row, i) => {
      const request = row.querySelector<HTMLElement>(".turn-request");
      const more = this.more[i];
      if (request === null || more === undefined) return;
      const open = this.unfolded.has(i);
      const folded = asking && !open;
      if (folded && request.getAttribute("data-folded") === null) measure = true;
      setAttr(request, "data-folded", folded ? "true" : null);
      setAttr(more, "aria-expanded", String(open));
      setText(more, open ? "Show less" : "Show all");
      // In the page only while it has something to unfold, so the row reads as it did when there is nothing to fold.
      if (asking && (open || request.getAttribute("data-overflows") === "true")) {
        if (more.parentNode !== row) request.after(more);
      } else if (more.parentNode !== null) more.remove();
    });
    if (measure) this.seeing.later(() => this.measureFolds());
  }

  /** Marks which folded requests are cut off, once laid out, so only those offer "Show all". */
  private measureFolds(): void {
    for (const request of this.turns.querySelectorAll<HTMLElement>(".turn-request[data-folded]")) {
      setAttr(request, "data-overflows", request.scrollHeight > request.clientHeight + 1 ? "true" : null);
    }
    if (this.last !== null) this.foldTurns(this.last);
  }

  private updateNow(state: OverlayState, labels: KeyLabels): void {
    const shown = state.phase !== "prompt" && state.request !== "";
    setShown(this.now, shown);
    if (!shown) return;
    const running = isRunning(state.phase);
    setText(this.request, inSentenceCase(state.request));
    setText(this.elapsed, elapsed(state.elapsedMs));
    const sharing = sharingLabel(state);
    setText(this.sharing, sharing);
    setShown(this.sharing, sharing !== "");
    const model = taskModelLabel(state);
    setText(this.model, model.text);
    setAttr(this.model, "title", model.title || null);
    setAttr(this.model, "data-brain", String(state.taskModel?.brain === true));
    setShown(this.model, model.text !== "");
    this.nowButtons.update(running ? (state.phase === "paused" ? [STOP] : [PAUSE, STOP]) : [], labels);
    this.updateSteps(state, running);
    this.updateAsk(state, labels);
    this.updateResult(state, labels);
  }

  /**
   * Rows are added as steps come; earlier rows are kept, never drawn again. A new instruction the agent read shows
   * among them, after the steps that came before it.
   */
  private updateSteps(state: OverlayState, running: boolean): void {
    const rows = this.steps.children;
    const lines = stepLines(state);
    while (rows.length > lines.length) rows[rows.length - 1]?.remove();
    lines.forEach((line, i) => {
      let row = rows[i];
      if (row === undefined) {
        row = el("li");
        this.steps.append(row);
      }
      setText(row, line.title);
      const current = running && line.step === state.steps.length - 1 && state.phase === "working";
      setAttr(row, "data-state", current ? "current" : "done");
      setAttr(row, "aria-current", current ? "step" : null);
      setAttr(row, "data-dry", line.dry ? "true" : null);
      setAttr(row, "data-kind", line.step === null ? "instruction" : null);
    });
    setShown(this.steps, lines.length > 0);
    this.foldSteps(state);
  }

  /**
   * While a question is open, the steps are folded to the last one, so the question opens near the top of the panel
   * instead of under them; "Show all N steps" unfolds them. Nothing is scrolled, and what counts as seen is unchanged.
   */
  private foldSteps(state: OverlayState): void {
    const id = state.phase === "confirm" ? (state.confirm?.id ?? "") : "";
    const rows = [...this.steps.children] as HTMLElement[];
    const foldable = id !== "" && rows.length > 1;
    const open = foldable && this.stepsUnfoldedFor === id;
    rows.forEach((row, i) => setShown(row, !foldable || open || i === rows.length - 1));
    setShown(this.stepsMore, foldable);
    setText(this.stepsMore, open ? "Show less" : `Show all ${rows.length} steps`);
    setAttr(this.stepsMore, "aria-expanded", String(open));
  }

  private updateAsk(state: OverlayState, labels: KeyLabels): void {
    let text = "";
    let buttons: ButtonSpec[] = [];
    if (state.phase === "confirm") {
      text = state.confirm?.question ?? "";
      buttons = answerButtons(state);
    } else if (state.phase === "paused") {
      text = pausedLine(state);
      buttons = state.resumable ? [RESUME] : [];
    } else if (state.phase === "guiding") {
      text = [state.guide?.title ?? "", guideMeta(state)].filter((part) => part !== "").join(" · ");
      buttons = [guideButton(state)];
    }
    setShown(this.ask, text !== "");
    setText(this.question, text);
    this.updateConfirmParts(state);
    this.askButtons.update(buttons, labels);
    this.updateScrollHint();
  }

  /**
   * Offer "Show the rest" only after the panel has looked for the parts to review and some remain out of view.
   */
  private updateScrollHint(): void {
    const state = this.last;
    const confirm = state?.phase === "confirm" ? state.confirm : null;
    const withheld =
      state !== null &&
      confirm !== null &&
      readyForReview(confirm) &&
      (confirm.picture === "none" || this.askPreview.image !== null) &&
      !canAllow(state) &&
      partsToSee(confirm).some((part) => !confirm.seen.includes(part));
    // Not while every part not yet seen is in view and only waiting out SEEN_AFTER_MS: there is nothing to scroll to.
    const shown =
      withheld && this.seenParts.hasLooked(confirm.id) && this.seeing.hidden?.() !== true && !this.seenParts.onlyWaiting();
    // Nothing about scrolling is left to read once Allow is offered or the question has gone.
    if (!withheld || confirm.id !== this.scrollHintSaidFor) {
      setText(this.scrollHintSaid, "");
      this.scrollHintSaidFor = withheld ? confirm.id : "";
      this.showRestFocusLentFor = "";
    }
    if (!shown) {
      if (this.scrollHint.parentNode !== null) {
        const focused = this.scrollHint.contains(this.node.ownerDocument.activeElement);
        this.scrollHint.remove();
        // Not left on the page, and not moved to an answer button: a second Enter must not answer. preventScroll, as
        // a scroll would change what is in view.
        if (focused) this.question.focus({ preventScroll: true });
        this.showRestFocusLentFor = focused && withheld ? confirm.id : "";
      }
      return;
    }
    const delta = this.towardUnseen();
    const words = scrollHint(confirm.allow || "Allow", delta < 0 ? "up" : delta > 0 ? "down" : "");
    setText(this.scrollHintText, words);
    setText(this.scrollHintSaid, words);
    if (this.scrollHint.parentNode !== this.askFoot) {
      this.askFoot.insertBefore(this.scrollHint, this.askButtons.node);
      if (this.showRestFocusLentFor === confirm.id && this.node.ownerDocument.activeElement === this.question) {
        this.showRest.focus({ preventScroll: true });
      }
      this.showRestFocusLentFor = "";
    }
    // Disabled only when nothing can be scrolled towards a part not yet seen.
    if (this.showRest.disabled !== (delta === 0)) this.showRest.disabled = delta === 0;
  }

  private towardUnseen(): number {
    const { scrollTop, scrollHeight, clientHeight } = this.body;
    return this.seenParts.towardUnseen({ up: scrollTop, down: Math.max(0, scrollHeight - clientHeight - scrollTop) }, PAGE_OVERLAP);
  }

  /**
   * Scrolls the panel body towards the first part not yet seen, up or down, one visible page at most. What counts as
   * seen is still only what the visibility check finds in view after the scroll.
   */
  private showUnseen(): void {
    this.body.scrollTop += this.towardUnseen();
  }

  /** The parts only a question has: who asks, its picture, the text in the area and the assistant's words. */
  private updateConfirmParts(state: OverlayState): void {
    const confirm = state.phase === "confirm" ? state.confirm : null;
    this.questionBlock.labelShown(confirm !== null);
    // The sticky footer keeps Skip and Show the rest visible even for a long text-only review.
    setAttr(this.ask, "data-picture", confirm !== null && needsPanelReview(confirm) ? confirm.picture : null);
    this.askPreview.update(confirmPreview(state), confirm?.id ?? "");
    setShown(this.pictureMissing, confirm?.picture === "missing");
    const lines = confirm?.screenText ?? [];
    const list = this.screenText.body;
    if (JSON.stringify(lines) !== JSON.stringify([...list.children].map((item) => item.textContent))) {
      // textContent only: what was read from a window is shown as it is, never taken as markup.
      list.replaceChildren(
        ...lines.map((line) => {
          const item = el("li");
          item.textContent = line;
          return item;
        }),
      );
    }
    setShown(this.screenText.node, lines.length > 0);
    const target = confirm?.target ?? null;
    setText(this.target.body, target === null ? "" : `\u201c${target}\u201d`);
    setShown(this.target.node, target !== null);
    this.watchSeen(state);
  }

  /** Watch only the requested parts. A missing picture cannot be replaced by a text-only review. */
  private watchSeen(state: OverlayState): void {
    const confirm = state.phase === "confirm" ? state.confirm : null;
    if (confirm === null || !readyForReview(confirm)) return this.seenParts.forget();
    const nodes = { picture: this.askPreview.image, question: this.question, screenText: this.screenText.node };
    const unseen: [AskPart, HTMLElement][] = [];
    for (const part of partsToSee(confirm)) {
      const node = nodes[part];
      if (node === null) return this.seenParts.forget();
      if (!confirm.seen.includes(part)) unseen.push([part, node]);
    }
    this.seenParts.watch(confirm.id, unseen);
  }

  private updateResult(state: OverlayState, labels: KeyLabels): void {
    const finished = ENDED.includes(state.phase) || state.phase === "undone";
    setShown(this.result, finished);
    markOutcome(this.result, state);
    setText(this.answer, finished ? state.message : "");
    setText(this.detail, state.phase === "failed" ? state.detail : "");
    setShown(this.detail, state.phase === "failed" && state.detail !== "");
    this.resultButtons.update(resultButtons(state, this.portable), labels);
  }
}

/**
 * Draws the overlay for a state. All behaviour lives in the reducer; this only shows it. `keys` is read on every draw;
 * `voice` says whether speech recognition works here, read on every draw: without it the mic is greyed out, its
 * tooltip says why, and listening that stopped on its own says so under the input. `true` or `false` is a fixed answer.
 */
export function createView(
  root: HTMLElement,
  emit: Emit,
  keys: () => KeyLabels,
  voice: boolean | VoiceInfo,
  readHistory: ReadHistory,
  seeing: Seeing = PAGE_SEEING,
  portable = false,
): Show {
  const info: VoiceInfo = typeof voice === "boolean" ? { available: voice } : voice;
  let pill: Pill | null = null;
  let panel: Panel | null = null;
  let focused = false;

  return (state) => {
    if (root.dataset["phase"] !== state.phase) root.dataset["phase"] = state.phase;
    if (state.phase === "idle") {
      if (root.firstChild !== null) root.replaceChildren();
      panel?.dropPreview();
      panel?.dropSteps();
      panel?.resetCloudPermissions();
      focused = false;
      return;
    }
    if (state.phase === "prompt" || state.view === "panel") {
      panel ??= new Panel(emit, info, readHistory, seeing, portable);
      if (root.firstChild !== panel.node) root.replaceChildren(panel.node);
      panel.update(state, keys());
      if (state.focused && !focused) panel.focus();
    } else {
      pill ??= new Pill(emit, portable);
      if (root.firstChild !== pill.node) root.replaceChildren(pill.node);
      pill.update(state, keys());
      panel?.dropPreview();
      if (state.sharing.kind !== "all") panel?.resetCloudPermissions();
    }
    focused = state.focused;
  };
}
