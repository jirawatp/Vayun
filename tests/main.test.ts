import { expect, it } from "vitest";

type Heard = { results: { isFinal: boolean; 0: { transcript: string } }[] };

class PageRecognition {
  static live: PageRecognition | null = null;
  onresult: ((event: Heard) => void) | null = null;
  start(): void {
    PageRecognition.live = this;
  }
  stop(): void {
    PageRecognition.live = null;
  }
}

const say = (transcript: string): void => PageRecognition.live?.onresult?.({ results: [{ isFinal: true, 0: { transcript } }] });
const note = (): string | null | undefined => document.querySelector("[data-part=voice-note]")?.textContent;

it("says at once that the mic is off after a short word was kept in the entry", async () => {
  document.body.innerHTML = '<div id="root"></div>';
  Object.assign(window, { webkitSpeechRecognition: PageRecognition });
  await import("../src/main");
  await expect.poll(note).toContain("The mic is off");
  expect(PageRecognition.live).toBeNull();
  document.querySelector<HTMLElement>("[aria-label=Microphone]")?.click();
  await expect.poll(() => PageRecognition.live).not.toBeNull();
  say("Export");
  expect(note()).toContain("That is short for a task");
  document.querySelector<HTMLElement>("[aria-label=Microphone]")?.click();
  expect([PageRecognition.live, note()]).toEqual([null, "Not listening. The mic is off."]);
});
