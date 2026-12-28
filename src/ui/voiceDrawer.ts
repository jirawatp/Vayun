import type { Intent } from "../core/intent";
import { isRunning, type OverlayState } from "../core/overlayState";
import { isVoiceEar, type VoiceEar, type VoiceProvider } from "../core/protocol";
import { el, setAttr, setShown, setText } from "./dom";
import { VOICE_UNAVAILABLE, type VoiceInfo } from "./voice";
import { CLOUD_SOURCES, keptSource, reasonOf, VoiceChecklist, type CloudSource, type VoiceSource } from "./voiceChecklist";
import { FULL_REACH } from "./voiceReach";

/** Added where the voice of this build only talks, so that nobody waits for it to act. */
export const ONLY_TALKS = "On this computer it only talks: it cannot start, change or answer a task.";
export const CLOUD_PRIVATE = "Cloud voice is off in Private mode";

/** Who receives the speech sent to a cloud provider. */
export const makerOf = (id: VoiceProvider): string => CLOUD_SOURCES[id].maker;

/** What each picture choice sends, and when. */
function pictureHints({ id, maker }: CloudSource): { task: string; idle: string } {
  if (id !== "gpt-live") {
    const each = (when: string, picture: string): string => `With each sentence you say while ${when}, one ${picture} goes to ${maker}.`;
    return { task: each("a task runs", "small picture of the task's window"), idle: each("no task runs", "picture of your whole screen") };
  }
  const stream = (when: string, what: string): string => `While ${when}, send ${maker} up to 1 frame per second of ${what}.`;
  return { task: stream("a task runs", "the task’s window"), idle: stream("no task runs", "your whole screen") };
}

/** True from the click that turns cloud voice on until it is off again. */
export const voiceActive = ({ liveVoice }: OverlayState): boolean => liveVoice.on || liveVoice.opening !== undefined;

function providerInUse({ liveVoice }: OverlayState): VoiceProvider | undefined {
  if (liveVoice.opening !== undefined) return liveVoice.opening;
  return liveVoice.on ? liveVoice.provider : undefined;
}

function dictationNote({ available, reason, onDevice }: VoiceInfo): string {
  if (!available) return typeof reason === "string" ? reason : VOICE_UNAVAILABLE;
  const where = onDevice
    ? "They are turned into text on this Mac."
    : "The system's speech recognition may send your audio to its maker, such as Microsoft on Windows.";
  return `Your words appear in the box as you speak. ${where}`;
}

/** A tick box with its label, and a line under it saying what a tick sends. */
class Choice {
  readonly box: HTMLInputElement;
  readonly node: HTMLElement;
  private readonly hint = el("span", { class: "cloud-screen-hint" });

  constructor(part: string, label: string, hint: string) {
    this.box = el("input", { type: "checkbox", "data-part": part });
    this.node = el("label", { class: "cloud-screen-option" }, [this.box, ` ${label}`, this.hint]);
    this.say(hint);
  }

  say(hint: string): void {
    setText(this.hint, hint);
  }
}

/**
 * Where speech goes: dictation, or a cloud provider with what it receives and costs. Cloud voice is off until the
 * person clicks its switch here or, with the switch left on, opens the bar: no remote request or spoken
 * word turns it on.
 */
export class VoiceDrawer {
  readonly node: HTMLElement;
  /** The cloud provider picked in the list; `null` is dictation. */
  private picked: CloudSource | null = null;
  /** How often the person picked in the list: an answer asked for before a pick does not undo it. */
  private picks = 0;
  /** The kept choice as last read or saved here. A different one was saved in setup, and the list changes to it. */
  private saved: VoiceSource | null = null;
  private last: OverlayState | null = null;
  private readonly sources = new Map<CloudSource | null, HTMLButtonElement>();
  private readonly isPrivate = el("p", { "data-part": "voice-private" }, [CLOUD_PRIVATE]);
  private readonly dictation = el("p");
  private readonly local = el("div", { "data-part": "voice-local" }, [el("strong", {}, ["Dictation"]), this.dictation]);
  private readonly heading = el("strong");
  private readonly billing = el("p", { "data-part": "voice-billing" });
  private readonly preview = el("div", { class: "cloud-preview" }, [
    el("p", {}, ["Talk in real time and optionally share your screen. GPT-Live cannot control your desktop."]),
    el("p", {}, ["When you speak, the app stops playback and pauses any running task. Click Resume to continue."]),
  ]);
  private readonly task = new Choice("cloud-screen-task", "Show the task's window", "");
  private readonly idle = new Choice("cloud-screen-idle", "Show my screen when no task runs", "");
  private readonly consent = new Choice(
    "cloud-continuous", "I agree to send all microphone audio to OpenAI continuously", "This includes pauses and short commands.",
  );
  private readonly cloud = el("div", { class: "cloud-screen", "data-part": "cloud-screen" }, [
    this.heading, this.billing, this.preview, this.task.node, this.idle.node, this.consent.node,
  ]);
  private readonly checklist: VoiceChecklist | null;
  private readonly unsaved = el("p", { class: "voice-error", role: "alert", "data-part": "voice-unsaved" });
  private readonly toggle = el("button", { type: "button", class: "btn cloud-switch", "data-part": "cloud-switch" });

  constructor(
    private readonly emit: (intent: Intent) => void,
    private readonly voice: VoiceInfo,
  ) {
    const list = [this.source(null, "Dictation", ""), ...Object.values(CLOUD_SOURCES).map((source) => this.source(source, source.label, source.note))];
    this.consent.box.addEventListener("change", () => this.redraw());
    for (const { box } of [this.task, this.idle]) box.addEventListener("change", () => this.keepPictures());
    this.toggle.addEventListener("click", () => this.flip());
    this.checklist = !voice.setup ? null : new VoiceChecklist(voice.setup, () => this.redraw(), (source) => void (this.saved = source));
    if (this.checklist !== null) this.cloud.append(this.checklist.node);
    this.node = el("div", { class: "drawer voice", "data-part": "voice-drawer" }, [
      el("div", { class: "voice-sources", role: "group", "aria-label": "Voice source" }, list),
      el("div", { class: "voice-about" }, [this.isPrivate, this.local, this.cloud, this.unsaved, this.toggle]),
    ]);
  }

  /** Unticks every box. `showKept` ticks the ones kept for the picked provider again; the GPT-Live preview keeps none. */
  reset(): void {
    for (const { box } of this.choices()) box.checked = false;
  }

  update(state: OverlayState): void {
    this.forgetEnded(state);
    const before = this.last;
    this.last = state;
    setShown(this.node, state.drawer === "voice");
    setText(this.dictation, dictationNote(this.voice));
    this.follow(state);
    this.showKept(state);
    this.checklist?.updateAudioOptions(state.voiceApprovals || this.task.box.checked || this.idle.box.checked);
    this.noticeOpening(before, state);
    const shared = state.sharing.kind === "all";
    const active = voiceActive(state);
    const fixed = active || !shared || isRunning(state.phase);
    for (const [source, button] of this.sources) {
      button.disabled = fixed;
      setAttr(button, "aria-pressed", String(source === this.picked));
    }
    for (const { box } of this.choices()) box.disabled = fixed;
    setShown(this.isPrivate, !shared);
    setShown(this.local, shared && this.picked === null);
    setShown(this.cloud, shared && this.picked !== null);
    if (this.picked !== null) this.describe(this.picked);
    this.updateToggle(state, fixed, active);
  }

  /** The picked voice whose boxes are kept: none for dictation and for the GPT-Live preview. */
  private get ear(): VoiceEar | null {
    const id = this.picked?.id;
    return isVoiceEar(id) ? id : null;
  }

  private showKept({ sharing, voicePictures }: OverlayState): void {
    if (this.ear === null || sharing.kind !== "all") return;
    const pictures = voicePictures[this.ear];
    this.task.box.checked = pictures?.task === true;
    this.idle.box.checked = pictures?.idle === true;
  }

  private keepPictures(): void {
    if (this.ear !== null) this.emit({ type: "keepPictures", provider: this.ear, pictures: { task: this.task.box.checked, idle: this.idle.box.checked } });
  }

  private noticeOpening(before: OverlayState | null, state: OverlayState): void {
    if (state.drawer === "voice" && before?.drawer !== "voice") this.checkSetup();
  }

  /** Looks at the setup only for an open drawer: finding a key may ask the keychain. */
  private checkSetup(): void {
    this.checklist?.show(this.picked);
    const picks = this.picks;
    void this.voice.setup?.chosen().then((kept) => {
      if (this.picks === picks && kept !== this.saved && !(this.last !== null && voiceActive(this.last))) this.showSaved(kept);
    }, () => {}); // Unread, the list stays on dictation, where the person can pick.
  }

  private showSaved(kept: VoiceSource): void {
    const pickedFirst = this.saved === null && this.picks > 0;
    this.saved = kept;
    const source = kept === "dictation" ? null : CLOUD_SOURCES[kept];
    if (pickedFirst || this.picked === source) return;
    this.pick(source);
    this.redraw();
  }

  /** Remembers a pick. A provider whose key is not in use yet is kept by the checklist, once the person says so. */
  private async keep(source: CloudSource | null): Promise<void> {
    const setup = this.voice.setup;
    const kept = source === null ? "dictation" : keptSource(source);
    if (!setup || kept === null) return;
    if (source !== null && (await setup.key(kept)).state !== "ready") return;
    if (this.picked !== source) return;
    await setup.choose(kept);
    this.saved = kept;
  }

  private choices(): Choice[] {
    return [this.task, this.idle, this.consent];
  }

  private source(source: CloudSource | null, label: string, note: string): HTMLButtonElement {
    const button = el("button", { type: "button", class: "voice-source", "data-source": source === null ? "local" : source.id }, [
      el("span", {}, [label]), el("span", { class: "voice-source-note" }, [note]),
    ]);
    button.addEventListener("click", () => {
      this.picks++;
      this.pick(source);
      this.redraw();
      void this.keep(source).catch((error: unknown) => setText(this.unsaved, `Your choice was not saved: ${reasonOf(error)}`));
    });
    this.sources.set(source, button);
    return button;
  }

  /** Consent is for one provider: another one shows its own. */
  private pick(source: CloudSource | null): void {
    this.reset();
    setText(this.unsaved, "");
    this.picked = source;
    if (this.last?.drawer === "voice") this.checklist?.show(source);
  }

  /** The GPT-Live preview asks for consent for each session, also after one that failed to start. */
  private forgetEnded(state: OverlayState): void {
    if (this.last !== null && voiceActive(this.last) && !voiceActive(state)) this.reset();
  }

  /** The list shows the provider in use, whoever chose it; Private mode clears every consent. */
  private follow(state: OverlayState): void {
    const provider = providerInUse(state);
    if (provider !== undefined && this.picked !== CLOUD_SOURCES[provider]) this.pick(CLOUD_SOURCES[provider]);
    if (state.sharing.kind !== "all") this.reset();
  }

  private describe(source: CloudSource): void {
    const preview = source.id === "gpt-live";
    setText(this.heading, `Speech goes to ${source.maker}`);
    setText(this.billing, this.ear !== null && this.checklist?.onlyTalks ? `${source.billing} ${ONLY_TALKS}` : source.billing);
    setShown(this.preview, preview);
    setShown(this.consent.node, preview);
    const hints = pictureHints(source);
    this.task.say(hints.task);
    this.idle.say(hints.idle);
    // No picture goes to a voice that only talks. A box ticked earlier stays, to be cleared.
    const { tasks } = (this.ear !== null && this.checklist?.reach) || FULL_REACH;
    for (const { node, box } of [this.task, this.idle]) setShown(node, tasks || box.checked);
  }

  /** Whether something the person has to do comes before the switch. The checklist shows unless all is there; never while
   *  a task runs, whose own clicks could reach it. */
  private unready(fixed: boolean): boolean {
    const ready = this.checklist?.ready;
    if (this.checklist !== null) setShown(this.checklist.node, !fixed && ready !== true);
    return ready === false || (this.picked?.id === "gpt-live" && !this.consent.box.checked);
  }

  private updateToggle(state: OverlayState, fixed: boolean, active: boolean): void {
    setShown(this.toggle, this.picked !== null);
    // The person can always stop a session, even when the permissions have just been cleared.
    const unready = this.unready(fixed);
    this.toggle.disabled = !active && (fixed || unready);
    setAttr(this.toggle, "aria-pressed", String(state.liveVoice.on));
    const on = state.liveVoice.on ? "Turn off cloud voice" : "Turn on cloud voice";
    setText(this.toggle, state.liveVoice.opening === undefined ? on : "Cancel");
  }

  private redraw(): void {
    if (this.last !== null) this.update(this.last);
  }

  private flip(): void {
    if (this.last !== null && voiceActive(this.last)) return this.emit({ type: "toggleLiveVoice" });
    if (this.picked === null) return;
    const { id } = this.picked;
    this.emit({
      type: "toggleLiveVoice", provider: id, screen: this.task.box.checked, screenIdle: this.idle.box.checked,
      ...(id === "gpt-live" ? { continuous: this.consent.box.checked } : {}),
    });
  }
}
