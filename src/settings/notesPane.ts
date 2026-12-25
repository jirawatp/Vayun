import { el } from "../ui/dom";
import type { AppNotes, NotesApi } from "./api";
import { english, type SettingsCopy } from "./settingsCopy";

/** Match the validation messages from notes.rs. Keep the app's own display name intact. */
function noteError(error: unknown, t: SettingsCopy): string {
  const message = error instanceof Error ? error.message : String(error);
  if (message === "Name the app the note is for.") return t(message, "กรอกชื่อแอปที่ต้องการใช้โน้ตนี้");
  if (message === "Write the note first.") return t(message, "กรอกข้อความก่อนเพิ่มโน้ต");
  if (message === "That note is already gone.") return t(message, "ลบโน้ตนี้ไปแล้ว");
  const length = /^A note can be (\d+) characters long\. This one has (\d+)\.$/.exec(message);
  if (length) return t(message, `โน้ตนี้มี ${length[2]} ตัวอักษร กรุณาย่อให้เหลือไม่เกิน ${length[1]} ตัวอักษร`);
  const full = /^(.+) has (\d+) notes, the most one app can have\. Remove one to add another\.$/.exec(message);
  if (full) return t(message, `${full[1]} มีโน้ตครบ ${full[2]} รายการแล้ว ลบโน้ตเดิมหนึ่งรายการก่อนเพิ่มโน้ตใหม่`);
  const apps = /^You can keep notes for (\d+) apps\./.exec(message);
  if (apps) return t(message, `มีโน้ตครบ ${apps[1]} แอปแล้ว ลบโน้ตทั้งหมดของแอปใดแอปหนึ่งก่อนเพิ่มแอปใหม่`);
  if (message.startsWith("Your app notes could not be read")) return t(message, "อ่านไฟล์โน้ตไม่ได้ ตรวจสอบไฟล์และสิทธิ์ในการอ่าน");
  if (message.startsWith("Your app notes could not be saved")) return t(message, "บันทึกโน้ตไม่ได้ ตรวจสอบพื้นที่ว่างและสิทธิ์ในการเขียนไฟล์");
  if (message.startsWith("Your app notes break a rule")) return t(message, "ข้อมูลในไฟล์โน้ตไม่ถูกต้อง ตรวจสอบชื่อแอป จำนวนโน้ต และความยาวข้อความ");
  return t(message, "จัดการโน้ตไม่สำเร็จ กรุณาลองอีกครั้ง");
}

/** The Settings pane that adds and removes notes for one app, and turns sending them off. */
export async function notesPane(into: HTMLElement, api: NotesApi, t: SettingsCopy = english): Promise<void> {
  const list = el("ul", { "data-part": "app-notes", class: "history", "aria-label": t("Saved notes", "โน้ตที่บันทึกไว้") });
  const never = el("input", { type: "checkbox" });
  const app = el("input", { type: "text", placeholder: t("e.g. Mail", "เช่น Mail") });
  const note = el("input", { type: "text", placeholder: t("Sign emails with “Best, Sam”", "ลงท้ายอีเมลว่า “ขอบคุณครับ”") });
  const add = el("button", { type: "button", class: "btn primary" }, [t("Add note", "เพิ่มโน้ต")]);

  let shown: AppNotes | null = null;

  /** Shows the notes a change returns; on refusal, the reason and the notes as they were before it. */
  const apply = async (change: Promise<AppNotes>): Promise<boolean> => {
    into.querySelector("[role=alert]")?.remove();
    try {
      fill(await change);
      return true;
    } catch (error) {
      if (shown !== null) fill(shown);
      into.append(el("p", { role: "alert", class: "alert" }, [noteError(error, t)]));
      return false;
    }
  };

  const fill = (notes: AppNotes): void => {
    shown = notes;
    never.checked = notes.neverSend;
    if (notes.apps.length === 0) return void list.replaceChildren(el("li", { class: "empty" }, [t("No notes yet.", "ยังไม่มีโน้ต")]));
    list.replaceChildren(
      ...notes.apps.map(({ app: name, notes: texts }) =>
        el("li", {}, [
          el("span", { class: "request" }, [name]),
          ...texts.map((text, index) => {
            const remove = el("button", {
              type: "button", class: "btn link",
              "aria-label": t(`Remove "${text}" from ${name}`, `ลบโน้ต “${text}” ของ ${name}`),
            }, [t("Remove", "ลบ")]);
            remove.addEventListener("click", () => void apply(api.removeAppNote(name, index)));
            return el("span", { class: "summary" }, [text, " ", remove]);
          }),
        ]),
      ),
    );
  };

  never.addEventListener("change", () => void apply(api.setNeverSendNotes(never.checked)));
  add.addEventListener("click", async () => {
    if (await apply(api.addAppNote(app.value, note.value))) note.value = "";
  });

  const label = (text: string, control: HTMLElement, hint: string): HTMLElement =>
    el("label", { class: control === never ? "field-row setting-toggle" : "field-row" }, [el("span", { class: "label" }, [text]), control, el("span", { class: "hint" }, [hint])]);

  into.append(
    el("p", { class: "hint" }, [t(
      "Vayun sends notes to the model provider only with a request for that app. Name the app in your request. On macOS, the app in front when you open the bar also counts.",
      "Vayun ส่งโน้ตให้ผู้ให้บริการโมเดลเฉพาะเมื่อคุณระบุชื่อแอปในคำขอ บน macOS จะรวมโน้ตของแอปที่ใช้อยู่ตอนเปิดแถบ Vayun ด้วย",
    )]),
    label(t("Never send notes", "เก็บโน้ตไว้ในเครื่องเท่านั้น"), never, t(
      "Turn this on to stop sharing all notes. Otherwise, Private mode includes the shared app’s notes with every request.",
      "เปิดเพื่อหยุดส่งโน้ตทุกแอป หากปิดไว้ โหมดส่วนตัวจะแนบเฉพาะโน้ตของแอปที่แชร์ไปกับทุกคำขอ",
    )),
    label(t("App", "ชื่อแอป"), app, t("Use the app’s display name. Up to 10 apps.", "ใช้ชื่อตามที่แสดงบนเครื่อง เพิ่มได้สูงสุด 10 แอป")),
    label(t("Note", "โน้ต"), note, t(
      "Up to 5 instructions per app, 200 characters each. Notes cannot change permission checks.",
      "เพิ่มคำแนะนำได้แอปละ 5 ข้อ ข้อละไม่เกิน 200 ตัวอักษร โน้ตไม่มีผลต่อกฎการขออนุญาต",
    )),
    add,
    el("h3", {}, [t("Saved notes", "โน้ตที่บันทึกไว้")]),
    list,
  );
  // Every change reads the file first, so none can succeed while it cannot be read.
  const readable = await apply(api.appNotes());
  never.disabled = add.disabled = !readable;
}
