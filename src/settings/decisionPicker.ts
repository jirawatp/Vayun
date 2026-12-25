import { PROVIDER_LIST } from "../core/providers";
import { el } from "../ui/dom";
import type { Settings, SettingsApi } from "./api";
import { modelField } from "./modelPicker";

type Choice = Pick<Settings, "decisionProvider" | "decisionModel" | "decisionAddress">;

interface Options {
  api: Pick<SettingsApi, "decisionKeyStatus" | "storeDecisionKey">;
  settings(): Settings;
  toggle(label: string, hint: string): HTMLElement;
  apply(choice: Choice): Promise<boolean>;
}

const choices = ["ollama", "lmstudio", "openai", "google", "deepseek", "openrouter", "custom"];
const providers = choices.flatMap((id) => PROVIDER_LIST.find((p) => p.id === id) ?? []);
const listed = (id: string) => providers.find((p) => p.id === id);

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
  const consent = el("input", { type: "checkbox" });
  const disclosure = el("span");
  const share = el("label", { class: "decision-consent" }, [consent, disclosure]);
  const about = el("p", { class: "hint" });
  const error = el("p", { class: "alert", "aria-live": "assertive" });
  const saved = el("p", { class: "ok", role: "status" });
  const submit = el("button", { class: "btn primary", type: "submit" }, ["Apply model"]);
  const fields = el("fieldset", {}, [
    modelField("Provider", selector), addressRow, modelRow, keyRow, about, share, error, submit, saved,
  ]);
  const form = el("form", { class: "model-picker" }, [fields]);
  const base = () => selector.value === "custom" ? address.value.trim() : "";
  const endpoint = () => listed(selector.value)?.address ?? base();

  function showActive(): void {
    const { decisionProvider: id, decisionModel: name, decisionAddress: url } = settings();
    const to = listed(id)?.address ?? url;
    const hint = id === "builtin" ? "Built-in · Checks English and Thai status messages offline." :
      `${listed(id)?.name ?? "Custom server"} · ${name} receives short new status labels at ${to} when enabled. ` +
      (to.startsWith("https://") ? "API charges may apply." : "");
    active.replaceChildren(toggle("Use the saved model for MCP plans", hint));
  }

  let revision = 0;
  let displayed = "";
  function checkKey(): void {
    if (keyRow.hidden) return;
    const checked = ++revision;
    void api.decisionKeyStatus(selector.value, base()).then((found) => {
      if (revision === checked && found) note.textContent = "Key saved for this destination. Paste a new one to replace it.";
    }, () => {
      if (revision === checked) note.textContent = "Could not check the system keychain.";
    });
  }

  function destination(): void {
    revision++;
    key.value = "";
    consent.checked = false;
    const to = endpoint();
    displayed = to;
    const remote = to.startsWith("https://") && (selector.value !== "custom" || validBase(to));
    keyRow.hidden = share.hidden = !remote;
    note.textContent = "Paste a separate key for this destination. Vayun saves it in the system keychain.";
    disclosure.textContent = remote ? `Allow Vayun to send short new status labels to ${to} when enabled. API charges may apply.` : "";
    about.textContent = to.startsWith("http://") && validBase(to) ?
      `Start the model server at ${to}. It receives only short new status labels. No key required.` : "";
  }

  function choose(): void {
    const id = selector.value;
    const current = settings();
    modelRow.hidden = id === "builtin";
    addressRow.hidden = id !== "custom";
    submit.hidden = id === "builtin" && id === current.decisionProvider;
    address.value = id === "custom" ? current.decisionAddress : "";
    model.value = id === current.decisionProvider ? current.decisionModel : "";
    model.placeholder = listed(id)?.exampleModel ?? "";
    error.textContent = saved.textContent = "";
    destination();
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
    if (id !== "builtin" && (!/^[A-Za-z0-9][A-Za-z0-9_./:+@-]{0,127}$/.test(name) || name.includes("://"))) {
      error.textContent = "Enter a model ID of up to 128 characters without spaces.";
      return model;
    }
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
    if (!await apply({ decisionProvider: id, decisionModel: name, decisionAddress: url })) return;
    showActive();
    choose();
    saved.textContent = settings().localDecisionModel ? "Model saved." : "Model saved. Turn on the switch above to use it.";
  }

  selector.addEventListener("change", choose);
  address.addEventListener("input", destination);
  address.addEventListener("change", () => {
    if (displayed !== endpoint()) destination();
    checkKey();
  });
  form.addEventListener("input", () => { error.textContent = saved.textContent = ""; });
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (fields.disabled) return;
    fields.disabled = true;
    error.textContent = saved.textContent = "";
    const invalid = await save().finally(() => { fields.disabled = false; });
    invalid?.focus();
  });
  showActive();
  selector.value = listed(settings().decisionProvider)?.id ?? "builtin";
  choose();
  return el("section", { class: "decision-picker" }, [
    el("h3", {}, ["MCP decision model"]), active,
    el("p", { class: "hint" }, ["Your main model still plans the steps. You decide what to approve. Status checks skip screenshots and stay off in Private mode."]),
    form,
  ]);
}
