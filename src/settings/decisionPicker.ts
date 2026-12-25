import { PROVIDER_LIST } from "../core/providers";
import { el } from "../ui/dom";
import type { Settings, SettingsApi } from "./api";
import { modelField } from "./modelPicker";

type Choice = Pick<Settings, "decisionProvider" | "decisionModel" | "decisionAddress" | "decisionVision">;

interface Options {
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
const modelError = "Enter a model ID of up to 128 characters without spaces.";

// Never render an exception, provider response or other untrusted text next to the credential.
function testFailure(code: unknown): string {
  switch (code) {
    case "key_missing": return "Paste an API key or use a destination with a saved key.";
    case "key_invalid": return "The key was rejected. Check it and try again.";
    case "key_denied": return "Access denied. Check the key’s permissions for this endpoint.";
    case "key_limited": return "The provider limited this request. Try again later.";
    case "key_model": return "This model is unavailable for Decisions. Check the Model ID and your access.";
    case "key_response": return "The model did not return the expected test answer.";
    case "key_quota": return "Check your API quota and billing settings.";
    case "key_request": return "The provider rejected the test request.";
    case "key_timeout": return "The test timed out. The provider may have received the request.";
    case "key_address": return "Check the provider and HTTPS base URL.";
    case "key_keychain": return "Could not read the saved key. Check your system keychain.";
    case "key_busy": return "Another check is in progress. Try again shortly.";
    case "key_unavailable": return "Could not complete the test. Check the address and connection.";
    default: return "Could not verify this key. Try again later.";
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
export function decisionPicker({ api, settings, toggle, apply }: Options): HTMLElement {
  const active = el("div");
  const selector = el("select", { name: "decisionProvider" }, [
    el("option", { value: "builtin" }, ["Built-in · Offline"]),
    ...providers.map((p) => el("option", { value: p.id }, [p.name])),
  ]);
  const text = { type: "text", spellcheck: "false", autocomplete: "off" };
  const address = el("input", { ...text, placeholder: "https://server.example/v1" });
  const addressRow = modelField("Base URL", address, el("span", { class: "hint" }, [
    "OpenAI-compatible server. Use HTTPS or HTTP on localhost. Leave out credentials and query parameters.",
  ]));
  const model = el("input", text);
  const modelRow = modelField("Model ID", model);
  const key = el("input", { ...text, type: "password" });
  const note = el("span", { class: "hint", role: "status" });
  const keyRow = modelField("API key", key, note);
  const test = el("button", { class: "btn", type: "button", "aria-describedby": "key-test-info" }, ["Test API key"]);
  const testInfo = el("span", { class: "hint", id: "key-test-info" });
  const testStatus = el("span", { role: "status" });
  const keyTest = el("div", { class: "decision-test" }, [test, el("div", {}, [testInfo, testStatus])]);
  const consent = el("input", { type: "checkbox" });
  const disclosure = el("span");
  const share = el("label", { class: "decision-consent" }, [consent, disclosure]);
  const vision = el("input", { type: "checkbox", name: "decisionVision", autocomplete: "off" });
  const visionNote = el("span", { class: "hint" });
  const pictures = el("label", { class: "decision-consent vision-consent" }, [
    vision, el("span", {}, [el("strong", {}, ["Allow window screenshots for action choices"]), visionNote]),
  ]);
  const revoke = el("button", { class: "btn link", type: "button" }, ["Turn off screenshots now"]);
  const about = el("p", { class: "hint" });
  const error = el("p", { class: "alert", "aria-live": "assertive" });
  const saved = el("p", { class: "ok", role: "status" });
  const submit = el("button", { class: "btn primary", type: "submit" }, ["Apply model"]);
  const fields = el("fieldset", {}, [
    modelField("Provider", selector), addressRow, modelRow, keyRow, keyTest, about, share, pictures, error, submit, saved,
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
    const hint = id === "builtin" ?
      "Built-in · Checks English and Thai status messages offline. For screenshot choices, select a vision model below." :
      `${listed(id)?.name ?? "Custom server"} · ${name} at ${to}. ` +
      (allowed ? "Status checks and screenshot choices allowed. " : "Status checks only. Screenshots off. ") +
      (to.startsWith("https://") ? "API charges may apply." : "");
    revoke.hidden = !allowed;
    active.replaceChildren(toggle("Use the saved model for MCP plans", privateMode ? `Paused in Private mode. ${hint}` : hint), revoke);
  }

  // A new destination or model always requires a new checkmark, even before Apply.
  function resetVision(restore = false): void {
    const to = endpoint();
    pictures.hidden = selector.value === "builtin" || !validBase(to);
    vision.checked = restore && !pictures.hidden && settings().decisionVision === true;
    approved = vision.checked ? scope() : "";
    visionNote.textContent = pictures.hidden ? "" :
      `For each choice, send one app-window screenshot, the goal and option descriptions to ${to}. ` +
      "They may contain private data. Private mode blocks sharing. Your approval rules still apply." +
      (to.startsWith("https://") ? " API charges may apply." : "");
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
      testStatus.textContent = "Enter the API key without spaces or line breaks.";
      key.focus();
      return;
    }
    const checked = ++testRevision;
    test.disabled = true;
    testStatus.className = "hint";
    testStatus.textContent = id === DECISIONS ? "Testing the selected model…" : "Checking key…";
    const current = () => checked === testRevision && id === selector.value && url === base()
      && name === model.value.trim() && pasted === key.value.trim();
    try {
      await api.testDecisionKey(id, url, pasted, id === DECISIONS ? name : "");
      if (!current()) return;
      testStatus.className = "ok";
      testStatus.textContent = id === DECISIONS ?
        "Decisions API test passed. The selected model returned the expected answer." :
        id === "custom" ?
        "The server accepted the request. Some servers list models without checking the key." :
        "Key check passed. Access to run the selected model is still unverified.";
    } catch (code) {
      if (!current()) return;
      testStatus.className = "alert";
      testStatus.textContent = testFailure(code);
    } finally {
      if (!current()) clearTest();
      test.disabled = false;
    }
  });

  function checkKey(): void {
    if (keyRow.hidden) return;
    const checked = ++revision;
    void api.decisionKeyStatus(selector.value, base()).then((found) => {
      if (revision === checked && found) note.textContent = "Key saved for this destination. Paste a new one to replace it.";
    }, () => {
      if (revision === checked) note.textContent = "Could not check the system keychain.";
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
    testInfo.textContent = selector.value === DECISIONS ?
      `Send one short test question to ${to}/decisions using the Model ID above and the entered or saved key. ` +
      "API charges may apply. No screenshots or task data are sent." :
      remote ?
      `Send the entered or saved key to ${to.replace(/\/+$/, "")}/${path}. No screenshots or model runs.` : "";
    note.textContent = "Click Apply model to save this key in the system keychain.";
    disclosure.textContent = remote ? `Allow Vayun to send short new status labels to ${to} when enabled. API charges may apply.` : "";
    about.textContent = selector.value === DECISIONS ?
      "Decisions defaults to GPT-6 Luna. Both OpenAI options share one decision key, separate from your main planner." :
      selector.value === "openai" ?
      "GPT-5.4 mini supports window images. Both OpenAI options share one decision key, separate from your main planner." :
      to.startsWith("http://") && validBase(to) ?
      `Start the model server at ${to} for status checks. No key required.` : "";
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
    model.placeholder = suggested || (listed(id)?.exampleModel ?? "");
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
      error.textContent = "Enter a valid HTTPS base URL or use HTTP on localhost.";
      return address;
    }
    if (id !== "builtin" && !validModel(name)) {
      error.textContent = modelError;
      return model;
    }
    if (vision.checked && (pictures.hidden || approved !== scope())) {
      resetVision();
      error.textContent = "The model changed. Review screenshot sharing before applying.";
      return vision;
    }
    const decisionVision = vision.checked;
    if (endpoint().startsWith("https://")) {
      if (!consent.checked) {
        error.textContent = "Review and allow sharing with this destination before applying.";
        return consent;
      }
      const pasted = key.value.trim();
      if (pasted && !/^[!-~]{1,1280}$/.test(pasted)) {
        error.textContent = "Enter the API key without spaces or line breaks.";
        return key;
      }
      clearTest();
      key.value = "";
      try {
        if (pasted) await api.storeDecisionKey(id, url, pasted);
        else if (!await api.decisionKeyStatus(id, url)) {
          error.textContent = "Paste a decision API key for this destination.";
          return key;
        }
      } catch {
        error.textContent = "Could not confirm the decision key. Check your system keychain and try again.";
        return key;
      }
    }
    if (!await apply({ decisionProvider: id, decisionModel: name, decisionAddress: url, decisionVision })) return;
    showActive();
    choose(true);
    saved.textContent = settings().localDecisionModel ? "Model saved." : "Model saved. Turn on the switch above to use it.";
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
      saved.textContent = "Screenshots turned off. Status settings are unchanged.";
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
  return el("section", { class: "decision-picker" }, [
    el("h3", {}, ["MCP decision model"]), active,
    el("p", { class: "hint" }, ["Your main model plans the steps and supplies the options. Status checks skip screenshots and stay off in Private mode."]),
    form,
  ]);
}
