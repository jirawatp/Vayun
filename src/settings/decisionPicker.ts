import { PROVIDER_LIST } from "../core/providers";
import { el } from "../ui/dom";
import type { Settings, SettingsApi } from "./api";
import { modelField } from "./modelPicker";
import { english, type SettingsCopy } from "./settingsCopy";

type Choice = Pick<Settings, "decisionProvider" | "decisionModel" | "decisionAddress" | "decisionVision">;

interface Options {
  t?: SettingsCopy;
  api: Pick<SettingsApi, "decisionKeyStatus" | "storeDecisionKey" | "testDecisionKey">;
  settings(): Settings;
  toggle(label: string, hint: string): HTMLElement;
  apply(choice: Choice | { decisionVision: false }): Promise<boolean>;
}

const choices = ["ollama", "lmstudio", "openai", "google", "deepseek", "openrouter", "custom"];
const DECISIONS = "openai-decisions";
const LUNA = "gpt-6-luna";
const providers = choices.flatMap((id) => {
  const provider = PROVIDER_LIST.find((p) => p.id === id);
  if (!provider) return [];
  if (id !== "openai") return [provider];
  return [
    { ...provider, id: DECISIONS, name: "OpenAI · Decisions" },
    { ...provider, name: "OpenAI · Chat Completions" },
  ];
});
const listed = (id: string) => providers.find((p) => p.id === id);
const validModel = (name: string) => /^[A-Za-z0-9][A-Za-z0-9_./:+@-]{0,127}$/.test(name) && !name.includes("://");

// Never render an exception, provider response or other untrusted text next to the credential.
function testFailure(code: unknown, t: SettingsCopy): string {
  switch (code) {
    case "key_missing": return t("Paste an API key to test it.", "วางคีย์ API ที่ต้องการทดสอบ");
    case "key_invalid": return t("The key was rejected. Check it and try again.", "ผู้ให้บริการไม่รับคีย์นี้ ตรวจสอบคีย์แล้วลองอีกครั้ง");
    case "key_denied": return t("Check that this key can access the service.", "ตรวจสอบว่าคีย์นี้มีสิทธิ์ใช้บริการที่เลือก");
    case "key_limited": return t("Too many requests. Try again later.", "ส่งคำขอถี่เกินไป ลองใหม่ภายหลัง");
    case "key_model": return t("This model is unavailable for Decisions. Check the Model ID and your access.",
      "ใช้รุ่นนี้กับ Decisions ไม่ได้ ตรวจสอบรหัสโมเดลและสิทธิ์การใช้งาน");
    case "key_response": return t("The model did not return the expected test answer.", "โมเดลตอบไม่ตรงกับคำตอบทดสอบที่คาดไว้");
    case "key_quota": return t("Check your API quota and billing settings.", "ตรวจสอบโควตา API และการชำระเงิน");
    case "key_request": return t("The provider rejected the test request.", "ผู้ให้บริการปฏิเสธคำขอทดสอบ");
    case "key_timeout": return t("The test timed out. The provider may have received the request.",
      "หมดเวลารอผลทดสอบ ผู้ให้บริการอาจได้รับคำขอแล้ว");
    case "key_address": return t("Check the provider and HTTPS base URL.", "ตรวจสอบผู้ให้บริการและที่อยู่ HTTPS");
    case "key_keychain": return t("Could not read the saved key. Check your system keychain.", "อ่านคีย์ที่บันทึกไว้ไม่ได้ ตรวจสอบที่เก็บคีย์ของระบบ");
    case "key_busy": return t("Wait for the current test to finish.", "รอให้การทดสอบที่กำลังทำอยู่เสร็จก่อน");
    case "key_unavailable": return t("Check the server address and connection.", "ตรวจสอบที่อยู่เซิร์ฟเวอร์และการเชื่อมต่อ");
    default: return t("Could not verify this key. Try again later.", "ตรวจสอบคีย์ไม่ได้ ลองใหม่ภายหลัง");
  }
}

// Only literal loopback HTTP is keyless. The core validates again before a key lookup or a request.
function validBase(address: string): boolean {
  if (address.length > 256 || !/^https?:\/\/[a-zA-Z0-9.\[\]:-]+(?:\/[a-zA-Z0-9._~/-]*)?$/.test(address)) return false;
  const authority = address.split("/")[2] ?? "";
  if (!URL.canParse(address) || authority.endsWith(":") || /\/\.{1,2}(?:\/|$)/.test(address)) return false;
  const { hostname, port, protocol } = new URL(address);
  if (port === "0" || hostname !== authority.toLowerCase().replace(/:\d+$/, "")) return false;
  if (hostname.split(".").some((part) => !part || part.startsWith("-") || part.endsWith("-"))) return false;
  return protocol === "https:" || ["localhost", "127.0.0.1", "[::1]"].includes(hostname);
}

/** Editing the draft never switches the provider or changes the main model. */
export function decisionPicker({ api, settings, toggle, apply, t = english }: Options): HTMLElement {
  const modelError = t("Enter a model ID of up to 128 characters without spaces.", "ใส่รหัสโมเดลไม่เกิน 128 ตัวอักษร โดยไม่เว้นวรรค");
  const keyError = t("Enter the API key without spaces or line breaks.", "ใส่คีย์ API โดยไม่เว้นวรรคหรือขึ้นบรรทัดใหม่");
  const charges = t("API charges may apply.", "อาจมีค่าบริการ API");
  const custom = t("Custom server", "เซิร์ฟเวอร์ที่กำหนดเอง");
  const active = el("div");
  const selector = el("select", { name: "decisionProvider" }, [
    el("option", { value: "builtin" }, [t("Built-in · Offline", "ตัวช่วยในเครื่อง · ออฟไลน์")]),
    ...providers.map((p) => el("option", { value: p.id }, [p.id === "custom" ? custom : p.name])),
  ]);
  const text = { type: "text", spellcheck: "false", autocomplete: "off" };
  const address = el("input", { ...text, placeholder: "https://server.example/v1" });
  const addressRow = modelField(t("Base URL", "ที่อยู่เซิร์ฟเวอร์"), address, el("span", { class: "hint" }, [
    t("Use an OpenAI-compatible HTTPS server or localhost. Leave out keys and query parameters.",
      "ใช้เซิร์ฟเวอร์ HTTPS ที่รองรับ OpenAI หรือ localhost ใส่เฉพาะที่อยู่โดยไม่แนบคีย์หรือพารามิเตอร์"),
  ]));
  const model = el("input", text);
  const modelRow = modelField(t("Model ID", "รหัสโมเดล"), model);
  const key = el("input", { ...text, type: "password" });
  const note = el("span", { class: "hint", role: "status" });
  const keyRow = modelField(t("API key", "คีย์ API"), key, note);
  const test = el("button", { class: "btn", type: "button", "aria-describedby": "key-test-info" }, [t("Test API key", "ทดสอบคีย์ API")]);
  const testInfo = el("span", { class: "hint", id: "key-test-info" });
  const testStatus = el("span", { role: "status" });
  const keyTest = el("div", { class: "decision-test" }, [test, el("div", {}, [testInfo, testStatus])]);
  const consent = el("input", { type: "checkbox" });
  const disclosure = el("span");
  const share = el("label", { class: "decision-consent" }, [consent, disclosure]);
  const vision = el("input", { type: "checkbox", name: "decisionVision", autocomplete: "off" });
  const visionNote = el("span", { class: "hint" });
  const pictures = el("label", { class: "decision-consent vision-consent" }, [
    vision, el("span", {}, [el("strong", {}, [t("Allow window screenshots for action choices", "ให้โมเดลดูภาพหน้าต่างเพื่อเลือกขั้นตอนถัดไป")]), visionNote]),
  ]);
  const revoke = el("button", { class: "btn link", type: "button" }, [t("Turn off screenshots now", "หยุดส่งภาพทันที")]);
  const about = el("p", { class: "hint" });
  const error = el("p", { class: "alert", "aria-live": "assertive" });
  const saved = el("p", { class: "ok", role: "status" });
  const submit = el("button", { class: "btn primary", type: "submit" }, [t("Apply model", "บันทึกโมเดล")]);
  const fields = el("fieldset", {}, [
    modelField(t("Provider", "ผู้ให้บริการ"), selector), addressRow, modelRow, about, keyRow, keyTest, share, pictures, error, submit, saved,
  ]);
  const form = el("form", { class: "model-picker" }, [fields]);
  const base = () => selector.value === "custom" ? address.value.trim() : "";
  const endpoint = () => listed(selector.value)?.address ?? base();
  const scope = () => JSON.stringify([selector.value, base(), model.value.trim()]);
  let approved = "";

  function showActive(): void {
    const { decisionProvider: id, decisionModel: name, decisionAddress: url, decisionVision, privateMode } = settings();
    const to = listed(id)?.address ?? url;
    const allowed = id !== "builtin" && decisionVision === true;
    const provider = id === "custom" ? custom : listed(id)?.name ?? custom;
    const hint = id === "builtin" ?
      t("Built-in · Checks English and Thai status messages offline. No screenshots.",
        "ตัวช่วยในเครื่อง · ตรวจข้อความสถานะไทยและอังกฤษแบบออฟไลน์ ไม่ใช้ภาพหน้าจอ") :
      `${provider} · ${name} · ${to} ` +
      (allowed ? t("Status checks and screenshot choices allowed.", "อนุญาตให้ตรวจสถานะและดูภาพหน้าต่าง") :
        t("Status checks only. Screenshots off.", "ตรวจเฉพาะข้อความสถานะ ปิดการส่งภาพ")) +
      (to.startsWith("https://") ? ` ${charges}` : "");
    revoke.hidden = !allowed;
    const pause = t("Paused in Private mode.", "พักการใช้ตัวช่วยในโหมดส่วนตัว");
    active.replaceChildren(toggle(t("Use the saved model for MCP plans", "ใช้โมเดลนี้กับแผนงานผ่าน MCP"),
      privateMode ? `${pause} ${hint}` : hint), revoke);
  }

  // A new destination or model always requires a new checkmark, even before Apply.
  function resetVision(restore = false): void {
    const to = endpoint();
    pictures.hidden = selector.value === "builtin" || !validBase(to);
    vision.checked = restore && !pictures.hidden && settings().decisionVision === true;
    approved = vision.checked ? scope() : "";
    visionNote.textContent = pictures.hidden ? "" :
      t(`Each choice sends one window image, the goal and option descriptions to ${to}. These may contain private data. Your approval rules still apply.`,
        `แต่ละครั้งจะส่งภาพหน้าต่าง 1 ภาพ เป้าหมาย และคำอธิบายตัวเลือกไปยัง ${to} ซึ่งอาจมีข้อมูลส่วนตัว ยังต้องขออนุญาตตามที่คุณตั้งไว้`) +
      (to.startsWith("https://") ? ` ${charges}` : "");
  }

  let revision = 0;
  let displayed = "";
  let displayedProvider = "";
  let testRevision = 0;
  function clearTest(): void {
    testRevision++;
    testStatus.textContent = "";
  }

  test.addEventListener("click", async () => {
    if (test.disabled || fields.disabled || keyTest.hidden) return;
    // Both OpenAI entries have the same base URL. Never make a paid request under a GET notice.
    if (displayedProvider !== selector.value) {
      choose();
      return;
    }
    if (displayed !== endpoint()) {
      destination();
      return;
    }
    const id = selector.value;
    const url = base();
    const name = model.value.trim();
    if (id === DECISIONS && !validModel(name)) {
      testStatus.className = "alert";
      testStatus.textContent = modelError;
      model.focus();
      return;
    }
    const pasted = key.value.trim();
    if (key.value && !/^[!-~]{1,1280}$/.test(pasted)) {
      testStatus.className = "alert";
      testStatus.textContent = keyError;
      key.focus();
      return;
    }
    const checked = ++testRevision;
    test.disabled = true;
    testStatus.className = "hint";
    testStatus.textContent = id === DECISIONS ? t("Testing the selected model…", "กำลังทดสอบโมเดลที่เลือก…") :
      t("Checking key…", "กำลังตรวจสอบคีย์…");
    const current = () => checked === testRevision && id === selector.value && url === base()
      && name === model.value.trim() && pasted === key.value.trim();
    try {
      await api.testDecisionKey(id, url, pasted, id === DECISIONS ? name : "");
      if (!current()) return;
      testStatus.className = "ok";
      testStatus.textContent = id === DECISIONS ?
        t("Decisions API test passed. The model answered correctly.", "ทดสอบ Decisions API ผ่าน โมเดลตอบถูกต้อง") :
        id === "custom" ?
          t("The server accepted the request. Some servers list models without checking the key.",
            "เซิร์ฟเวอร์รับคำขอแล้ว บางเซิร์ฟเวอร์แสดงรายชื่อโมเดลได้โดยไม่ตรวจคีย์") :
          t("Key check passed. Access to run the selected model is still unverified.", "คีย์ผ่านการตรวจสอบแล้ว ยังไม่ได้ทดสอบเรียกโมเดลที่เลือก");
    } catch (code) {
      if (!current()) return;
      testStatus.className = "alert";
      testStatus.textContent = testFailure(code, t);
    } finally {
      if (!current()) clearTest();
      test.disabled = false;
    }
  });

  function checkKey(): void {
    if (keyRow.hidden) return;
    const checked = ++revision;
    void api.decisionKeyStatus(selector.value, base()).then((found) => {
      if (revision === checked && found) note.textContent = t("Key saved for this destination. Leave blank to keep it.",
        "มีคีย์สำหรับปลายทางนี้แล้ว เว้นว่างเพื่อใช้คีย์เดิม");
    }, () => {
      if (revision === checked) note.textContent = t("Could not check the system keychain.", "ตรวจสอบที่เก็บคีย์ของระบบไม่ได้");
    });
  }

  function destination(restore = false): void {
    revision++;
    clearTest();
    key.value = "";
    consent.checked = false;
    const to = endpoint();
    displayed = to;
    displayedProvider = selector.value;
    const remote = to.startsWith("https://") && (selector.value !== "custom" || validBase(to));
    keyRow.hidden = keyTest.hidden = share.hidden = !remote;
    const path = selector.value === "openrouter" ? "key" : "models";
    const checkURL = `${to.replace(/\/+$/, "")}/${path}`;
    testInfo.textContent = selector.value === DECISIONS ?
      t(`Uses the entered or saved key to test this model with one question at ${to}/decisions. No screenshots or task data.`,
        `ใช้คีย์ที่กรอกหรือคีย์เดิมทดสอบโมเดลด้วยคำถาม 1 ข้อที่ ${to}/decisions ไม่ส่งภาพหรือข้อมูลงาน`) + ` ${charges}` :
      remote ? t(`Checks the entered or saved key at ${checkURL}. No screenshots or model runs.`,
        `ตรวจสอบคีย์ที่กรอกหรือคีย์เดิมที่ ${checkURL} ไม่ส่งภาพหรือเรียกโมเดล`) : "";
    note.textContent = t("Test before saving. Apply model saves this key in the system keychain.",
      "ทดสอบก่อนได้ คีย์จะถูกเก็บในระบบจัดการรหัสผ่านของเครื่องเมื่อกดบันทึกโมเดล");
    disclosure.textContent = remote ? t(`Share status messages with ${to} when enabled. ${charges}`,
      `อนุญาตให้ส่งข้อความสถานะสั้น ๆ ไปยัง ${to} ${charges}`) : "";
    about.textContent = selector.value === DECISIONS || selector.value === "openai" ?
      t("Both OpenAI options share a key separate from your main model.", "ทั้งสองตัวเลือกของ OpenAI ใช้คีย์ร่วมกัน แยกจากคีย์โมเดลหลัก") :
      to.startsWith("http://") && validBase(to) ?
        t(`Start the model server at ${to}. No key required.`, `เปิดเซิร์ฟเวอร์โมเดลที่ ${to} ได้เลย ไม่ต้องใช้คีย์`) : "";
    about.hidden = !about.textContent;
    resetVision(restore);
  }

  function choose(restore = false): void {
    const id = selector.value;
    const current = settings();
    modelRow.hidden = id === "builtin";
    addressRow.hidden = id !== "custom";
    submit.hidden = id === "builtin" && id === current.decisionProvider;
    address.value = id === "custom" ? current.decisionAddress : "";
    // Offer an editable, image-capable model for a new OpenAI selection. Preserve existing choices.
    const suggested = id === DECISIONS ? LUNA : id === "openai" ? "gpt-5.4-mini" : "";
    model.value = id === current.decisionProvider ? current.decisionModel : suggested;
    const example = listed(id)?.exampleModel;
    model.placeholder = suggested || (example === "YOUR_MODEL_ID" ? t("Enter the model ID", "ใส่รหัสโมเดล") : example ?? "");
    error.textContent = saved.textContent = "";
    destination(restore);
    checkKey();
  }

  async function save(): Promise<HTMLInputElement | void> {
    const id = selector.value;
    const url = base();
    const name = id === "builtin" ? "" : model.value.trim();
    if (displayed !== endpoint()) destination();
    if (id === "custom" && !validBase(url)) {
      error.textContent = t("Enter a valid HTTPS base URL or use HTTP on localhost.", "ใส่ที่อยู่ HTTPS ที่ถูกต้อง หรือใช้ HTTP บน localhost");
      return address;
    }
    if (id !== "builtin" && !validModel(name)) {
      error.textContent = modelError;
      return model;
    }
    if (vision.checked && (pictures.hidden || approved !== scope())) {
      resetVision();
      error.textContent = t("The model changed. Review screenshot sharing before applying.", "คุณเปลี่ยนโมเดลแล้ว ตรวจสอบสิทธิ์ส่งภาพอีกครั้งก่อนบันทึก");
      return vision;
    }
    const decisionVision = vision.checked;
    if (endpoint().startsWith("https://")) {
      if (!consent.checked) {
        error.textContent = t("Review and allow sharing status messages before saving.", "ตรวจสอบปลายทางและอนุญาตให้ส่งข้อความสถานะก่อนบันทึก");
        return consent;
      }
      const pasted = key.value.trim();
      if (pasted && !/^[!-~]{1,1280}$/.test(pasted)) {
        error.textContent = keyError;
        return key;
      }
      clearTest();
      key.value = "";
      try {
        if (pasted) await api.storeDecisionKey(id, url, pasted);
        else if (!await api.decisionKeyStatus(id, url)) {
          error.textContent = t("Paste a decision API key for this destination.", "ใส่คีย์ API สำหรับปลายทางนี้");
          return key;
        }
      } catch {
        error.textContent = t("Could not confirm the key. Check your system keychain and try again.", "ยืนยันคีย์ไม่ได้ ตรวจสอบที่เก็บคีย์ของระบบแล้วลองอีกครั้ง");
        return key;
      }
    }
    if (!await apply({ decisionProvider: id, decisionModel: name, decisionAddress: url, decisionVision })) return;
    showActive();
    choose(true);
    saved.textContent = settings().localDecisionModel ? t("Model saved.", "บันทึกโมเดลแล้ว") :
      t("Model saved. Turn on the switch above to use it.", "บันทึกโมเดลแล้ว เปิดสวิตช์ด้านบนเพื่อเริ่มใช้งาน");
  }

  selector.addEventListener("change", () => choose());
  key.addEventListener("input", clearTest);
  key.addEventListener("change", clearTest);
  address.addEventListener("input", () => destination());
  address.addEventListener("change", () => {
    if (displayed !== endpoint()) destination();
    checkKey();
  });
  const modelChanged = () => { clearTest(); resetVision(); };
  model.addEventListener("input", modelChanged);
  model.addEventListener("change", modelChanged);
  vision.addEventListener("change", () => { approved = vision.checked ? scope() : ""; });
  revoke.addEventListener("click", async () => {
    if (fields.disabled) return;
    fields.disabled = revoke.disabled = true;
    try {
      if (!await apply({ decisionVision: false })) return;
      resetVision();
      showActive();
      saved.textContent = t("Screenshots turned off. Status settings are unchanged.", "หยุดส่งภาพแล้ว การตั้งค่าตรวจสถานะยังเหมือนเดิม");
    } finally {
      fields.disabled = revoke.disabled = false;
    }
  });
  form.addEventListener("input", () => { error.textContent = saved.textContent = ""; });
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (fields.disabled) return;
    fields.disabled = revoke.disabled = true;
    error.textContent = saved.textContent = "";
    const invalid = await save().finally(() => { fields.disabled = revoke.disabled = false; });
    invalid?.focus();
  });
  showActive();
  selector.value = listed(settings().decisionProvider)?.id ?? "builtin";
  choose(true);
  return el("div", { class: "decision-picker" }, [
    el("section", { class: "settings-group" }, [
      el("h2", {}, [t("Saved model", "โมเดลที่บันทึกไว้")]),
      el("p", { class: "hint" }, [t(
        "Your main model plans the work. This helper checks status using text only. With permission, a vision model can pick an action from the plan. It pauses in Private mode.",
        "โมเดลหลักวางแผนงาน ตัวช่วยตรวจสถานะจากข้อความ หากคุณอนุญาต โมเดลที่อ่านภาพได้จะช่วยเลือกขั้นตอนจากแผน ตัวช่วยจะพักในโหมดส่วนตัว",
      )]),
      active,
    ]),
    el("section", { class: "settings-group" }, [
      el("h2", {}, [t("Choose a model", "เลือกโมเดล")]),
      form,
    ]),
  ]);
}
