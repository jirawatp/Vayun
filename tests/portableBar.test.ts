import { afterEach, expect, it, vi } from "vitest";
import { defaultBindings } from "../src/core/shortcuts";
import { demoAllows, demoInputError, isPortableBar } from "../src/ui/portableBar";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.doUnmock("../src/transport/tauriShell");
  window.history.replaceState(null, "", "/");
});

it("requires the dedicated binary and the explicit bar URL before saying the session is simulated", () => {
  const query = new URLSearchParams("view=bar&portable=1");
  const demo = { portableDemo: true };
  expect(isPortableBar(query, demo)).toBe(true);
  for (const other of [null, {}, { portableDemo: "true" }, { portableDemo: false }]) {
    expect(isPortableBar(query, other)).toBe(false);
  }
  for (const url of ["view=bar", "portable=1", "view=ink&portable=1", "view=bar&portable=0"]) {
    expect(isPortableBar(new URLSearchParams(url), demo)).toBe(false);
  }
});

it("keeps remote requests, steering and invalid text out of the local script", () => {
  expect(demoAllows({ type: "drive", text: "Export" }, "prompt")).toBe(false);
  expect(demoAllows({ type: "submit", text: "Export", remote: "other" }, "prompt")).toBe(false);
  expect(demoAllows({ type: "submit", text: "Change" }, "working")).toBe(false);
  expect(demoAllows({ type: "toggleMic" }, "prompt")).toBe(false);
  expect(demoAllows({ type: "stop" }, "confirm")).toBe(true);
  expect(demoInputError("Export\n\tไฟล์")).toBe("");
  expect(demoInputError("a".repeat(8192))).toBe("");
  expect(demoInputError("ก".repeat(3000))).not.toBe("");
  expect(demoInputError("a\0b")).not.toBe("");
});

it("uses the desktop transport and keeps the offline label, approvals and stop across panel and pill", async () => {
  const listeners = new Map<string, (payload: string) => void>();
  const calls: string[] = [];
  const commands: Record<string, unknown>[] = [];
  const escape: unknown[] = [];
  const listen = (name: string, handle: (payload: string) => void) => {
    listeners.set(name, handle);
    return () => listeners.delete(name);
  };
  const invoke = async (name: string, args?: Record<string, unknown>): Promise<unknown> => {
    calls.push(name);
    if (name === "get_settings") return {
      portableDemo: true, defaultView: "pill", mode: "background", micOn: true, showShortcutHints: true,
    };
    if (name === "platform") return "windows";
    if (name === "get_bindings") return defaultBindings("windows");
    if (name === "send_command") commands.push(JSON.parse(String(args?.["line"])));
    if (name === "set_escape") escape.push(args?.["on"]);
    return null;
  };
  vi.doMock("../src/transport/tauriShell", () => ({
    inTauri: () => true,
    tauriShell: { listen, invoke },
    listenJson: async (name: string, handle: (payload: string) => void) => { listen(name, handle); },
  }));
  const listenForSpeech = vi.fn();
  vi.stubGlobal("SpeechRecognition", class { start = listenForSpeech; });
  vi.stubGlobal("ResizeObserver", class { observe() {} });
  window.history.replaceState(null, "", "/index.html?view=bar&portable=1&fake=1");
  document.body.innerHTML = '<div id="root"></div>';
  await import("../src/main");
  await expect.poll(() => calls.includes("bar_listening")).toBe(true);
  expect(listeners.has("remote")).toBe(false);
  const shortcut = (name: string) => listeners.get("shortcut")!(name);
  const key = (code: string) => window.dispatchEvent(new KeyboardEvent("keydown", { code, ctrlKey: true, cancelable: true }));
  const input = () => document.querySelector<HTMLTextAreaElement>("textarea")!;
  const run = () => document.querySelector<HTMLButtonElement>("[data-part=run]")!;
  const type = (text: string) => {
    input().value = text;
    input().dispatchEvent(new Event("input"));
  };
  shortcut("toggle");
  expect(document.querySelector(".panel")?.textContent).toContain("Offline demo");
  expect(document.querySelector(".panel")?.textContent).not.toMatch(/History|Settings|Voice|Background/);
  expect(document.querySelector("[aria-label=Microphone]")).toBeNull();
  expect(document.querySelectorAll(".segment")).toHaveLength(3);
  // History is absent. Leave Redo to the text field.
  expect(key("KeyY")).toBe(true);
  for (const code of ["KeyD", "Comma", "Digit2"]) key(code);
  type("ก".repeat(3000));
  run().click();
  expect(commands).toHaveLength(0);
  type("Export");
  run().click();
  const task = commands[0]?.["task"];
  expect(task).toEqual(expect.any(String));
  expect(commands).toEqual([{ dir: "command", type: "start", task, text: "Export", mode: "act", ui: ["confirm_picture"] }]);
  expect(document.querySelector(".pill")?.textContent).toContain("Offline demo");
  expect(document.querySelector(".pill")?.textContent).toContain("Stop");
  const event = (payload: object) => listeners.get("agent-event")!(JSON.stringify({ dir: "event", task, ...payload }));
  event({ type: "step", n: 1, title: "Reading the window", dry: false });
  shortcut("toggle");
  expect(input().disabled).toBe(true);
  expect(run().disabled).toBe(true);
  expect(input().placeholder).not.toContain("Change course");
  expect(key("KeyP")).toBe(false);
  event({ type: "paused", reason: "Paused", resumable: true });
  expect(key("KeyP")).toBe(false);
  event({ type: "resumed" });
  const id = "native-" + "0".repeat(32);
  event({ type: "confirm", id, question: "Demo: Open File?", allow: "Allow" });
  key("Backspace");
  shortcut("stop");
  expect(commands.slice(1)).toEqual([
    { dir: "command", type: "pause", task },
    { dir: "command", type: "resume", task },
    { dir: "command", type: "answer", task, id, allow: false },
    { dir: "command", type: "stop", task },
  ]);
  expect(escape).toEqual([true, false]);
  expect(calls).toContain("take_focus");
  expect(calls).toContain("return_focus");
  expect(calls.some((name) => name.includes("voice") || name === "open_settings" || name === "list_history")).toBe(false);
  expect(listenForSpeech).not.toHaveBeenCalled();
});
