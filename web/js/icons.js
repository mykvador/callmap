// @ts-check
import { svg, h } from "./dom.js";

const paths = {
  graph:
    "M5 9V6a2 2 0 0 1 2-2h4M5 15v3a2 2 0 0 0 2 2h4M8 12h8 M2 9h6v6H2z M16 9h6v6h-6z M11 1h6v6h-6z M11 17h6v6h-6z",
  grid: "M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z",
  list: "M4 6h1m4 0h11M4 12h1m4 0h11M4 18h1m4 0h11",
  folder:
    "M2.5 18V5.5A1.5 1.5 0 0 1 4 4h5l2 3h9a1.5 1.5 0 0 1 1.5 1.5V18a2 2 0 0 1-2 2h-15a2 2 0 0 1-2-2ZM3 10h18",
  file: "M6 2h8l5 5v15H5V2zM14 2v6h5M8.5 12H15m-6.5 4H14",
  code: "M8 6l-6 6 6 6M16 6l6 6-6 6M14 3l-4 18",
  search: "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0ZM15 15l6 6",
  bookmark: "M6 3h12a1 1 0 0 1 1 1v17l-7-4-7 4V4a1 1 0 0 1 1-1Z",
  history: "M3 5v5h5 M3 10a9 9 0 1 1 1.5 7M12 7v5l3 2",
  impact: "M8 12a4 4 0 1 0 8 0 4 4 0 1 0-8 0ZM5 5a10 10 0 0 0 0 14M19 5a10 10 0 0 1 0 14M8 2l1 3 M15 19l1 3",
  path: "M7 18a2.5 2.5 0 1 0-5 0 2.5 2.5 0 0 0 5 0ZM7 18h9.5a3.25 3.25 0 0 0 0-6.5H8A3.25 3.25 0 0 1 8 5h12m-3.5-3.5L20 5l-3.5 3.5",
  layers: "M2 7l10-5 10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5",
  download: "M12 2v13m-5-5 5 5 5-5M3 15v5h18v-5",
  copy: "M8 8h13v13H8zM16 5V3H3v13h2",
  fit: "M4 9V4h5m6 0h5v5m0 6v5h-5m-6 0H4v-5M9 9h6v6H9z",
  expand: "M14 3h7v7M21 3l-8 8m-3 10H3v-7m0 7 8-8",
  shrink: "M21 10h-7V3m0 7 7-7M3 14h7v7m0-7-7 7",
  plus: "M12 5v14M5 12h14",
  minus: "M5 12h14",
  close: "M6 6l12 12M18 6 6 18",
  arrow: "M5 12h14m-6-6 6 6-6 6",
  back: "M20 12H4m6 6-6-6 6-6",
  next: "M9 5l7 7-7 7",
  down: "M5 9l7 7 7-7",
  reset: "M3 5v6h6 M3 11a9 9 0 1 1 2 7",
  sun: "M7 12a5 5 0 1 0 10 0 5 5 0 0 0-10 0ZM12 1v2m0 18v2M1 12h2m18 0h2M4 4l1.5 1.5m13 13L20 20M4 20l1.5-1.5m13-13L20 4",
  menu: "M3 6h18M3 12h18M3 18h18",
  pin: "M8 3h8m-7 0v6l-4 4v2h14v-2l-4-4V3M12 15v7",
  check: "M4 12l5 5L20 6",
  command:
    "M8 8h8v8H8ZM8 8H5a3 3 0 1 1 3-3v3Zm8 0V5a3 3 0 1 1 3 3h-3Zm0 8h3a3 3 0 1 1-3 3v-3Zm-8 0v3a3 3 0 1 1-3-3h3Z",
  warning: "M12 3L2 21h20zM12 9v5m0 3v.4",
  panel: "M3 4h18v16H3zM15 4v16",
  keyboard: "M2 5h20v14H2zM5 9h1m3 0h1m3 0h1m3 0h1M5 12h1m3 0h1m3 0h1m3 0h1M8 15h8",
  settings: "M3 6h5m4 0h9M3 12h11m4 0h3M3 18h2m4 0h12 M8 4h4v4H8zM14 10h4v4h-4zM5 16h4v4H5z",
};

/** @param {keyof typeof paths} name @param {number} [size] */
export function icon(name, size = 17) {
  const el = svg("svg", {
    class: "icon",
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    "stroke-width": 1.8,
    "stroke-linejoin": "round",
    "stroke-linecap": "round",
    "aria-hidden": "true",
  });
  el.append(svg("path", { d: paths[name] }));
  return el;
}

/** @param {keyof typeof paths} name @param {string} title @param {()=>void} click @param {string} [text] */
export function tool(name, title, click, text) {
  return h(
    "button",
    { type: "button", class: "tool", title, "aria-label": title, onclick: click },
    icon(name),
    text,
  );
}
