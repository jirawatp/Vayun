import { wordmark } from "../ui/brand";
import { el } from "../ui/dom";
import type { SettingsCopy } from "./settingsCopy";

const pages = {
  mcp: ["MCP connections", "เชื่อมต่อ MCP", "codex claude code cursor harness client approvals agent เชื่อมต่อ ตัวแทน อนุญาต ยืนยัน ถาม"],
  decision: ["Decision model", "โมเดลช่วยตัดสินใจ", "mcp api key test openai decisions luna ollama screenshot vision action คีย์ ทดสอบ ภาพ หน้าจอ สถานะ"],
  models: ["Models", "โมเดลงานหลัก", "model api key provider demo voice streaming gemini qwen local โมเดล คีย์ เสียง ทดลอง"],
  privacy: ["Privacy and safety", "สิทธิ์และความปลอดภัย", "private mode pixels only pause keyboard mouse ask click voice history background approvals confirm input พิกเซล ภาพ หยุด เมาส์ คลิก คีย์บอร์ด ไมค์ ความเป็นส่วนตัว แอป ยืนยัน อนุญาต เสียง ประวัติ"],
  appearance: ["Appearance", "หน้าตาและภาษา", "language mascot avatar bar startup launch login microphone lumi overlay ภาษา ไทย ไมค์ เสียง เปิดเครื่อง ลูมิ อวตาร แถบ"],
  shortcuts: ["Shortcuts", "แป้นพิมพ์ลัด", "hotkey shortcut keyboard escape stop pause คีย์ลัด ปุ่มลัด หยุด"],
  notes: ["Notes for one app", "โน้ตแต่ละแอป", "app notes instructions บันทึก ข้อความ หมายเหตุ"],
  history: ["History", "ประวัติงาน", "clear tasks delete ล้าง ลบ ย้อนหลัง"],
  updates: ["Updates", "อัปเดต", "version github download รุ่น เวอร์ชัน ดาวน์โหลด"],
} as const;
export type Pane = keyof typeof pages;
export const isPane = (value: string): value is Pane => Object.hasOwn(pages, value);
export const pageName = (id: Pane, t: SettingsCopy): string => t(pages[id][0], pages[id][1]);

const groups = [
  ["Agents & models", "เอเจนต์และโมเดล", ["mcp", "decision", "models"]],
  ["Preferences", "การใช้งาน", ["privacy", "appearance", "shortcuts"]],
  ["Data & app", "ข้อมูลและแอป", ["notes", "history", "updates"]],
] as const;

const paths = {
  mcp: "M9 14l6-6M6 10l-2 2a5 5 0 0 0 7 7l2-2M18 14l2-2a5 5 0 0 0-7-7l-2 2",
  decision: "M12 3l5 5-5 5-5-5zM7 8H4v9m13-9h3v9M2 15l2 2 2-2m12 0 2 2 2-2M12 13v8",
  models: "M12 3l9 5-9 5-9-5zM3 12l9 5 9-5M3 16l9 5 9-5",
  privacy: "M12 2l8 3v6q0 6-8 11-8-5-8-11V5zM8.7 11.5l2.4 2.4 4.5-5",
  appearance: "M4 4h16a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM12 17v3m-4 0h8M3 8h18",
  shortcuts: "M4 5h16q2 0 2 2v10q0 2-2 2H4q-2 0-2-2V7q0-2 2-2zM6 9h.1m3.9 0h.1m3.9 0h.1m3.9 0h.1M6 12h.1m3.9 0h.1m3.9 0h.1m3.9 0h.1M8 15.4h8",
  notes: "M5 3h14v13l-5 5H5zM14 21v-5h5M8 8h8m-8 4h6",
  history: "M3 5v5h5M3 10a9 9 0 1 1 1 7m8-10v5l3 2",
  updates: "M4 10a8 8 0 0 1 14-4l2 3m0-5v5h-5m5 5a8 8 0 0 1-14 4l-2-3m0 5v-5h5",
  search: "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0zM15 15l6 6",
  language: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0zM3 12h18M12 3c-5 4-5 14 0 18 5-4 5-14 0-18z",
  next: "M9 5l7 7-7 7",
};
export function settingsIcon(name: keyof typeof paths): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const icon = document.createElementNS(ns, "svg");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", paths[name]);
  icon.setAttribute("viewBox", "0 0 24 24");
  icon.setAttribute("aria-hidden", "true");
  icon.setAttribute("class", "settings-icon");
  icon.append(path);
  return icon;
}

/** Filter static page labels and keywords only. Never index form or history content. */
export function settingsNavigation(t: SettingsCopy, show: (next: Pane) => void) {
  const label = t("Search settings", "ค้นหาการตั้งค่า");
  const search = el("input", { type: "search", placeholder: label, "aria-label": label, autocomplete: "off", spellcheck: "false" });
  const nav = el("nav", { "aria-label": t("Settings", "การตั้งค่า") });
  const none = el("p", { class: "hint", role: "status" });
  const sidebar = el("aside", { class: "settings-sidebar" }, [
    wordmark(), el("div", { class: "settings-search" }, [settingsIcon("search"), search]), nav, none,
  ]);
  const items = groups.map(([en, th, ids]) => {
    const group = el("div", { class: "nav-group" }, [el("div", { class: "nav-heading" }, [t(en, th)])]);
    nav.append(group);
    const links = ids.map((id) => {
      const button = el("button", { type: "button", class: "nav-item", "data-page": id }, [settingsIcon(id), pageName(id, t)]);
      button.addEventListener("click", () => {
        if (button.hasAttribute("aria-current")) clear();
        else show(id);
      });
      group.append(button);
      return { id, button, terms: pages[id].join(" ").toLowerCase() };
    });
    return { group, links };
  });
  function filter() {
    const query = search.value.trim().toLowerCase().split(/\s+/);
    for (const { group, links } of items) {
      for (const { button, terms } of links) button.hidden = !query.every((term) => terms.includes(term));
      group.hidden = links.every(({ button }) => button.hidden);
    }
    none.textContent = items.every(({ group }) => group.hidden) ? t("No matching settings", "ไม่พบเมนูที่ค้นหา") : "";
  }
  const clear = () => { search.value = ""; filter(); };
  search.addEventListener("input", filter);
  search.addEventListener("keydown", (event) => {
    if (event.isComposing) return;
    if (event.key === "Escape") clear();
    if (event.key === "Enter") nav.querySelector<HTMLButtonElement>("button:not([hidden])")?.click();
  });
  function select(page: Pane) {
    clear();
    for (const { links } of items) {
      for (const { button, id } of links) {
        if (page === id) button.setAttribute("aria-current", "page");
        else button.removeAttribute("aria-current");
      }
    }
  }
  return { sidebar, select };
}
