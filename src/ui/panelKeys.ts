import type { Intent } from "../core/intent";
import type { OverlayState } from "../core/overlayState";
import { routeKey } from "../core/shortcutRouter";
import { defaultBindings, keyLabels, keysOf, NO_KEY_LABELS, type Bindings, type KeyLabels, type KeyPress, type Platform } from "../core/shortcuts";
import type { Settings } from "../settings/api";
import type { Invoker } from "./shellSync";

/** Where the bar reads its shortcuts from. */
export interface ShortcutSource {
  readonly platform: Platform;
  bindings(): Promise<Bindings>;
  showHints(): Promise<boolean>;
}

export async function shellShortcuts(shell: Invoker): Promise<ShortcutSource> {
  const platform = (await shell.invoke("platform")) as Platform;
  return {
    platform,
    bindings: async () => (await shell.invoke("get_bindings")) as Bindings,
    showHints: async () => ((await shell.invoke("get_settings")) as Settings).showShortcutHints,
  };
}

/** The browser preview has no shell: Mac defaults, hints on. */
export function previewShortcuts(): ShortcutSource {
  return { platform: "mac", bindings: async () => defaultBindings("mac"), showHints: async () => true };
}

/** The overlay as the panel keys need it. `Controller` is one. */
export interface KeyTarget {
  readonly current: OverlayState;
  accepts?(intent: Intent): boolean;
  handle(intent: Intent): void;
}

/** The bar's shortcuts as last read: the key caps it draws and the panel keys it answers. */
export class PanelKeys {
  private constructor(
    private readonly source: ShortcutSource,
    private bindings: Bindings,
    private showHints: boolean,
  ) {}

  // The bar already reads these settings at startup and receives them on changes.
  // Other callers can still ask the source for the current preference.
  static async load(source: ShortcutSource, showHints?: boolean): Promise<PanelKeys> {
    return new PanelKeys(source, await source.bindings(), showHints ?? await source.showHints());
  }

  async reload(showHints?: boolean): Promise<void> {
    this.bindings = await this.source.bindings();
    this.showHints = showHints ?? await this.source.showHints();
  }

  labels(): KeyLabels {
    return this.showHints ? keyLabels(this.bindings, this.source.platform) : NO_KEY_LABELS;
  }

  /** Answers a key pressed while the panel has the keyboard. A key that means nothing now reaches the page. */
  press(event: KeyPress & Pick<KeyboardEvent, "preventDefault">, target: KeyTarget): void {
    const keys = keysOf(event);
    const intent = keys === null ? null : routeKey(keys, this.bindings, target.current);
    if (intent === null || target.accepts?.(intent) === false) return;
    event.preventDefault();
    target.handle(intent);
  }
}
