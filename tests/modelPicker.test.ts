// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import type { ModelRef } from "../src/core/modelRef";
import { PROVIDER_LIST } from "../src/core/providers";
import type { KeyStatus } from "../src/settings/api";
import { createModelPicker, isReady, type ModelChange, type ModelChoice, type ModelPickerApi } from "../src/settings/modelPicker";

const OPENROUTER: ModelRef = { provider: "openrouter", model: "anthropic/claude-haiku-5.5" };

class FakeApi implements ModelPickerApi {
  /** Every write in the order it happened. */
  writes: string[] = [];
  found = new Set<string>();
  addressFound = false;
  addressOpen = false;
  failStatus = false;
  failStore = false;
  failModel: string | null = null;
  keyStatus = async (provider: string): Promise<KeyStatus> => {
    if (this.failStatus) throw new Error("unavailable");
    const variable = PROVIDER_LIST.find((listed) => listed.id === provider)?.keyVariable ?? null;
    const saved = variable !== null && this.found.has(variable);
    return { variable, found: variable === null || saved, source: saved ? "keychain" : null, addressFound: this.addressFound, addressOpen: this.addressOpen };
  };
  storeKey = async (variable: string, key: string): Promise<void> => {
    if (this.failStore) throw new Error(`backend said ${key}`);
    this.writes.push(`key ${variable}=${key}`);
    this.found.add(variable);
  };
  saveModel = async ({ model, customAddress }: ModelChange): Promise<void> => {
    if (this.failModel !== null) throw new Error(this.failModel);
    this.writes.push(`model ${model.provider}/${model.model}${customAddress === undefined ? "" : ` at ${customAddress}`}`);
  };
}

let root: HTMLElement;
let api: FakeApi;
let saved: ModelChoice[];

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
const open = async (model: ModelRef = OPENROUTER, customAddress: string | null = null): Promise<void> => {
  root.replaceChildren(createModelPicker(api, { inUse: { model, customAddress }, saveLabel: "Save", actions: [], saved: (choice) => void saved.push(choice) }));
  await flush();
};
const row = (label: string): HTMLElement | null =>
  [...root.querySelectorAll("label")].find((node) => node.querySelector(".label")?.textContent === label && !node.hidden) ?? null;
const control = (label: string): HTMLInputElement => {
  const found = row(label)?.querySelector<HTMLInputElement>("input, select");
  if (found === null || found === undefined) throw new Error(`no control ${label}`);
  return found;
};
const pick = async (provider: string): Promise<void> => {
  control("Provider").value = provider;
  control("Provider").dispatchEvent(new Event("change"));
  await flush();
};
const save = async (): Promise<void> => {
  root.querySelector<HTMLButtonElement>("button[type=submit]")!.click();
  await flush();
};
const alert = (): string => root.querySelector("[role=alert]")?.textContent ?? "";

beforeEach(() => {
  document.body.innerHTML = '<main id="root"></main>';
  root = document.getElementById("root") as HTMLElement;
  api = new FakeApi();
  saved = [];
});

describe("model picker", () => {
  it("offers every listed provider by name", async () => {
    await open();
    const options = [...root.querySelectorAll("option")].map((option) => [option.value, option.textContent]);
    expect(options).toEqual(PROVIDER_LIST.map((provider) => [provider.id, provider.name]));
  });

  it.each(PROVIDER_LIST.map((provider) => [provider.id, provider] as const))("saves a model from %s", async (id, provider) => {
    await open();
    await pick(id);
    control("Model").value = "some-model";
    if (provider.keyVariable !== null) control("API key").value = " sk-test ";
    const customAddress = provider.address === null ? "https://my-server/v1" : null;
    if (customAddress !== null) control("Address").value = ` ${customAddress} `;
    await save();
    expect(api.writes).toEqual([
      ...(provider.keyVariable === null ? [] : [`key ${provider.keyVariable}=sk-test`]),
      `model ${id}/some-model${customAddress === null ? "" : ` at ${customAddress}`}`,
    ]);
    expect(saved).toEqual([{ model: { provider: id, model: "some-model" }, customAddress }]);
    expect(alert()).toBe("");
  });

  it("starts with the saved model and shows it again after looking at another provider", async () => {
    await open({ provider: "openai", model: "my-model" });
    expect(control("Provider").value).toBe("openai");
    expect(control("Model").value).toBe("my-model");
    await pick("openrouter");
    expect(control("Model").value).toBe("qwen/qwen4-35b-a3b");
    await pick("openai");
    expect(control("Model").value).toBe("my-model");
  });

  it("starts at the first provider and its suggested model when Demo is on", async () => {
    await open({ provider: "demo", model: "scripted" });
    expect(control("Provider").value).toBe("openrouter");
    expect(control("Model").value).toBe("qwen/qwen4-35b-a3b");
  });

  it("leaves the model empty with an example when none was tested", async () => {
    await open();
    await pick("deepseek");
    expect(control("Model").value).toBe("");
    expect(control("Model").placeholder).toBe("deepseek-flash");
  });

  it("names where to get a key, and asks for none when the provider needs none", async () => {
    await open();
    expect(root.textContent).toContain("openrouter.ai/keys");
    await pick("ollama");
    expect(row("API key")).toBeNull();
    expect(root.textContent).toContain("No key needed");
  });

  it("says when a key is already set, and saves without a new one", async () => {
    api.found.add("ANTHROPIC_API_KEY");
    await open();
    await pick("anthropic");
    expect(root.textContent).toContain("ANTHROPIC_API_KEY is set.");
    control("Model").value = "claude-haiku-5-5";
    await save();
    expect(api.writes).toEqual(["model anthropic/claude-haiku-5-5"]);
  });

  it("does not save without a model", async () => {
    await open();
    await pick("ollama");
    control("Model").value = "  ";
    await save();
    expect(alert()).toBe("Enter a model ID.");
    expect(api.writes).toEqual([]);
    expect(document.activeElement).toBe(control("Model"));
  });

  it("does not save without a key the provider needs", async () => {
    await open();
    await save();
    expect(alert()).toBe("Paste your OpenRouter key.");
    expect(api.writes).toEqual([]);
    expect(saved).toEqual([]);
    expect(document.activeElement).toBe(control("API key"));
  });

  it("saves a custom server without a key", async () => {
    await open();
    expect(row("Address")).toBeNull();
    await pick("custom");
    control("Address").value = "http://localhost:8000/v1";
    control("Model").value = "my-model";
    await save();
    expect(api.writes).toEqual(["model custom/my-model at http://localhost:8000/v1"]);
  });

  it("shows the saved address again, and keeps it while another provider is in use", async () => {
    api.found.add("OPENROUTER_API_KEY");
    await open(OPENROUTER, "https://my-server/v1");
    await save();
    expect(api.writes).toEqual(["model openrouter/anthropic/claude-haiku-5.5"]);
    expect(saved).toEqual([{ model: OPENROUTER, customAddress: "https://my-server/v1" }]);
    await pick("custom");
    expect(control("Address").value).toBe("https://my-server/v1");
  });

  it("warns of an address that sends the key, requests and pictures unencrypted", async () => {
    const warning = (): string => root.querySelector<HTMLElement>("p.warn:not([hidden])")?.textContent ?? "";
    const type = (address: string): void => {
      control("Address").value = address;
      control("Address").dispatchEvent(new Event("input", { bubbles: true }));
    };
    await open({ provider: "custom", model: "my-model" }, "http://192.168.1.20:8000/v1");
    for (const part of ["key", "requests", "pictures", "unencrypted"]) expect(warning()).toContain(part);
    for (const safe of ["https://my-server/v1", "http://localhost:8000/v1", "http://127.0.0.1:8000/v1", "http://[::1]:8000/v1", "", "http://"]) {
      type(safe);
      expect(warning(), safe).toBe("");
    }
    for (const exposed of ["http://my-server/v1", " HTTP://my-server/v1", "http://localhost.example/v1"]) {
      type(exposed);
      expect(warning(), exposed).toContain("unencrypted");
    }
    // It is a warning and stops nothing. No other provider has it.
    type("http://my-server/v1");
    await save();
    expect(api.writes).toEqual(["model custom/my-model at http://my-server/v1"]);
    expect(warning()).toContain("unencrypted");
    await pick("ollama");
    expect(warning()).toBe("");
  });

  it("warns of such an address from the shell too, unless another one is entered", async () => {
    const warning = (): string => root.querySelector<HTMLElement>("p.warn:not([hidden])")?.textContent ?? "";
    api.addressFound = true;
    api.addressOpen = true;
    await open({ provider: "custom", model: "my-model" });
    expect(warning()).toContain("unencrypted");
    control("Address").value = "https://my-server/v1";
    control("Address").dispatchEvent(new Event("input", { bubbles: true }));
    expect(warning()).toBe("");
  });

  it("does not save a custom server without an address", async () => {
    await open({ provider: "custom", model: "my-model" });
    await save();
    expect(alert()).toBe("Enter the server address.");
    expect(document.activeElement).toBe(control("Address"));
    expect(api.writes).toEqual([]);
  });

  it("uses the address from the shell when none is entered, and says so", async () => {
    api.addressFound = true;
    await open({ provider: "custom", model: "my-model" });
    expect(control("Address").placeholder).toBe("VAYUN_API_BASE is set");
    await save();
    expect(saved).toEqual([{ model: { provider: "custom", model: "my-model" }, customAddress: null }]);
  });

  it.each([
    "my server",
    "my-server:8000",
    "localhost:8000/v1",
    "http:my-server/v1",
    "https://",
    "https://my-server/v1?",
    "https://my-server/v1#",
    "ftp://my-server",
    "https://user@my-server/v1",
    "https://:secret@my-server/v1",
    "https://my-server/v1?key=secret",
    "https://my-server/v1#secret",
  ])("refuses %s as an address, so no key ends up in the settings file", async (address) => {
    await open({ provider: "custom", model: "my-model" });
    control("Address").value = address;
    control("API key").value = "sk-test";
    await save();
    expect(alert()).toBe("Enter an address that starts with http:// or https://, with no key in it.");
    expect(api.writes).toEqual([]);
  });

  it("forgets a pasted key when the provider changes, so it never goes to another one", async () => {
    await open();
    control("API key").value = "sk-openrouter";
    await pick("openai");
    expect(control("API key").value).toBe("");
  });

  it("keeps the model in use when the key could not be saved, without showing the key", async () => {
    api.failStore = true;
    await open();
    await pick("openai");
    control("Model").value = "some-model";
    control("API key").value = "sk-secret";
    await save();
    expect(alert()).toBe("Could not confirm that OPENAI_API_KEY was saved. Check your system keychain and try again.");
    expect(root.textContent).not.toContain("sk-secret");
    expect(api.writes).toEqual([]);
    expect(saved).toEqual([]);
  });

  it("says why the model could not be saved and can be tried again", async () => {
    api.found.add("OPENROUTER_API_KEY");
    api.failModel = "The disk is full";
    await open();
    await save();
    expect(alert()).toBe("The disk is full");
    expect(saved).toEqual([]);
    api.failModel = null;
    await save();
    expect(alert()).toBe("");
    expect(saved).toEqual([{ model: OPENROUTER, customAddress: null }]);
    expect(document.activeElement?.textContent).toBe("Save");
  });

  it("says when the key could not be checked, and does not save", async () => {
    api.failStatus = true;
    await open();
    expect(root.textContent).toContain("Could not check the API key.");
    await save();
    expect(alert()).toBe("Could not check the API key. Try again.");
    expect(api.writes).toEqual([]);
  });

  it("shows the last picked provider's key when an earlier check answers late", async () => {
    let answerFirst: (status: KeyStatus) => void = () => {};
    const check = api.keyStatus;
    api.keyStatus = (provider) =>
      provider === "openai" ? new Promise((resolve) => (answerFirst = resolve)) : check(provider);
    await open();
    await pick("openai");
    await pick("anthropic");
    answerFirst({ variable: "OPENAI_API_KEY", found: true, source: "keychain", addressFound: false });
    await flush();
    expect(root.textContent).not.toContain("OPENAI_API_KEY");
    expect(root.textContent).toContain("console.anthropic.com");
  });

  it("is locked while it saves, so one click saves once", async () => {
    api.found.add("OPENROUTER_API_KEY");
    let finish: () => void = () => {};
    let calls = 0;
    api.saveModel = () => (calls++, new Promise<void>((resolve) => (finish = resolve)));
    await open();
    await save();
    expect(root.querySelector("fieldset")!.disabled).toBe(true);
    await save();
    expect(calls).toBe(1);
    finish();
    await flush();
    expect(root.querySelector("fieldset")!.disabled).toBe(false);
  });
});

describe("isReady", () => {
  const custom: ModelRef = { provider: "custom", model: "my-model" };
  const status = (found: boolean, addressFound: boolean): KeyStatus => ({ variable: "KEY", found, source: found ? "keychain" : null, addressFound });

  it("asks for the key of a listed service, whatever address is saved", () => {
    expect(isReady({ model: OPENROUTER, customAddress: "https://my-server/v1" }, status(false, true))).toBe(false);
    expect(isReady({ model: OPENROUTER, customAddress: null }, status(true, false))).toBe(true);
  });

  it("asks for the address of a custom server, from Settings or the shell, and not for its key", () => {
    expect(isReady({ model: custom, customAddress: null }, status(true, false))).toBe(false);
    expect(isReady({ model: custom, customAddress: "https://my-server/v1" }, status(false, false))).toBe(true);
    expect(isReady({ model: custom, customAddress: null }, status(false, true))).toBe(true);
  });
});
