/** The speaker button's choice, kept in the overlay window's storage: on unless it was turned off. */
const KEY = "vayun.voiceSound";

export const loadVoiceSound = (storage: Pick<Storage, "getItem">): boolean => storage.getItem(KEY) !== "off";
export const saveVoiceSound = (storage: Pick<Storage, "setItem">, on: boolean): void => storage.setItem(KEY, on ? "on" : "off");
