import { el } from "./dom";

/** The name next to the mark already labels it for screen readers. */
export const wordmark = (): HTMLElement => el("div", { class: "brand" }, [
  el("img", { src: "/brand/logo.svg", alt: "", width: "28", height: "28" }),
  el("span", {}, ["Vayun"]),
]);
