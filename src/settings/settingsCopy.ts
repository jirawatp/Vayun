/** Settings window language is independent of the language used for tasks and speech. */
export type SettingsCopy = (en: string, th: string) => string;
export const english: SettingsCopy = (en) => en;
export const thai: SettingsCopy = (_, th) => th;

const languageKey = "vayun.settings.language";
export function settingsLanguage(taskLanguage: string): "en" | "th" {
  try {
    const language = localStorage.getItem(languageKey);
    if (language === "en" || language === "th") return language;
  } catch { /* Storage may be unavailable in an embedded webview. */ }
  return taskLanguage === "th" || navigator.language.split("-")[0] === "th" ? "th" : "en";
}

export function rememberLanguage(language: "en" | "th"): void {
  try { localStorage.setItem(languageKey, language); } catch { /* Use it for this window only. */ }
}
