import { takesRequest, takesSteering, type OverlayState } from "./overlayState";

/** The most a request may hold in the Windows app, in UTF-8: `REQUEST_BYTES` in limits.rs. */
export const REQUEST_LIMIT = 16 * 1024;

/** As `amend` in steering.rs writes a change after the task. */
const CHANGED = "\n\nChanged while it ran: ";

const bytes = (text: string): number => new TextEncoder().encode(text).length;

/** The characters at the end of `text` that do not fit in `room` bytes. */
function over(text: string, room: number): number {
  // No character takes more than three bytes for each unit of its length.
  if (text.length * 3 <= room || bytes(text) <= room) return 0;
  const characters = [...text];
  let left = room;
  const fits = characters.findIndex((one) => (left -= bytes(one)) < 0);
  return characters.length - fits;
}

/** What is left for a change: the agent keeps the task and every change it took in one text. */
function roomForChange(state: OverlayState, limit: number): number {
  const taken = state.instructions.map(({ text }) => CHANGED + text).join("");
  return limit - bytes(state.request + taken + CHANGED);
}

/** Why `text` cannot be sent as it is, or "" when it can: said while it is still in the box. */
export function tooLong(state: OverlayState, text: string): string {
  const { requestLimit } = state;
  const change = takesSteering(state);
  if (requestLimit === null || (!change && !takesRequest(state.phase))) return "";
  const extra = over(text.trim(), change ? roomForChange(state, requestLimit) : requestLimit);
  if (extra === 0) return "";
  const count = extra === 1 ? "one character" : `${extra.toLocaleString("en")} characters`;
  return `Too long to send${change ? " together with the task" : ""}. Take out at least ${count}.`;
}
