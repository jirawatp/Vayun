import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const pages = readdirSync("src", { recursive: true, encoding: "utf8" }).filter((path) => /\.(tsx?|html)$/.test(path));
const texts = ["index.html", ...pages.map((path) => `src/${path}`)].map((path) => readFileSync(path, "utf8"));

describe("what the pages use of Tauri", () => {
  it("is what the Windows build leaves in the program", () => {
    // That build leaves out every other command of Tauri. A page that needs one needs its permission in
    // src-tauri/capabilities/windows.json too.
    const used = texts.flatMap((text) => [...text.matchAll(/@tauri-apps\/([\w/-]+)/g)].map((match) => match[1]));
    expect(new Set(used)).toEqual(new Set(["api/core", "api/event"]));
    for (const text of texts) expect(text).not.toMatch(/data-tauri-drag-region|plugin:\w/);
  });
});
