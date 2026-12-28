import { setShown, setText } from "../ui/dom";
import { FULL_REACH, TALK_ONLY, type VoiceReach } from "../ui/voiceReach";
import type { Settings, SettingsApi } from "./api";
import type { SettingsCopy } from "./settingsCopy";

/** One switch, whether it is on, and what cloud voice must be able to do for it to mean anything. */
interface VoiceSwitch {
  row: HTMLElement;
  on: boolean;
  needs: keyof VoiceReach;
}

/**
 * Leaves out the switches of `section` that cloud voice cannot follow in this build. One that is still on stays, says
 * so and can be turned off: the core refuses cloud voice while approvals by voice are on. The page never waits here.
 */
export function withinReach(
  section: HTMLElement,
  switches: VoiceSwitch[],
  { api, settings, t }: { api: Pick<SettingsApi, "platform" | "voiceReach">; settings: Settings; t: SettingsCopy },
): HTMLElement {
  const cannot = t(
    "Cloud voice cannot do this on this computer now. If it does not start, turn this off.",
    "ตอนนี้เสียงบนคลาวด์ยังทำแบบนี้ในเครื่องนี้ไม่ได้ หากเปิดเสียงไม่ได้ ให้ปิดสวิตช์นี้",
  );
  const rows = switches.map(({ row, ...rest }) => {
    const hint = row.querySelector(".hint") as HTMLElement;
    return { row, hint, about: hint.textContent, ...rest };
  });
  const draw = (reach: VoiceReach): void => {
    for (const { row, hint, about, on, needs } of rows) {
      setShown(row, reach[needs] || on);
      // A voice that works on tasks may follow the switch, so what it can do wrong stays in sight.
      setText(hint, reach.tasks ? about : cannot);
    }
    setShown(section, rows.some(({ row }) => !row.hidden));
  };
  if (api.platform() !== "windows") draw(FULL_REACH);
  else {
    draw(TALK_ONLY);
    void api.voiceReach(settings.voiceSource).then(draw, () => {});
  }
  return section;
}
