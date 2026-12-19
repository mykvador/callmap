// @ts-check
import { h, svg } from "./dom.js";
import { bounds } from "./flow-model.js";
import { relation } from "./flow-render.js";
import { label } from "./names.js";

/** @typedef {import("./flow-model.js").Layout} Layout */

/** @param {Layout} model */
export function dot(model) {
  const lines = ["digraph callmap {", "  rankdir=LR;", "  node [shape=box];"];
  for (const { sym: s } of model.nodes.values()) {
    const text = label(s, true) + (s.path ? "\n" + s.path + ":" + (s.line ?? 1) : "");
    lines.push(`  n${s.id} [label=${JSON.stringify(text)}];`);
  }
  for (const l of model.links.values()) {
    const style = l.kind === "via" ? "dashed" : l.kind === "data" ? "dotted" : "solid";
    lines.push(`  n${l.src.id} -> n${l.dst.id} [style=${style}, label=${JSON.stringify(relation(l))}];`);
  }
  return lines.join("\n") + "\n}\n";
}

/** @param {SVGElement} src @param {Layout} model */
function snapshot(src, model) {
  const b = bounds(model);
  const out = svg("svg", {
    width: b.width,
    height: b.height,
    viewBox: `${b.left} ${b.top} ${b.width} ${b.height}`,
  });
  const bg = getComputedStyle(src.parentElement ?? src).backgroundColor;
  out.append(svg("rect", { x: b.left, y: b.top, width: b.width, height: b.height, fill: bg }));
  const copy = /** @type {SVGElement} */ (src.cloneNode(true));
  const originals = src.querySelectorAll("*");
  copy.querySelectorAll("*").forEach((el, i) => {
    const style = getComputedStyle(originals[i]);
    for (const prop of [
      "fill",
      "stroke",
      "stroke-width",
      "stroke-linecap",
      "stroke-linejoin",
      "stroke-dasharray",
      "font-size",
      "font-weight",
      "text-anchor",
      "letter-spacing",
    ]) {
      el.setAttribute(prop, style.getPropertyValue(prop));
    }
    el.removeAttribute("tabindex");
    if (el.tagName === "text") el.setAttribute("font-family", "monospace");
  });
  copy.querySelectorAll(".node-menu,.port,.catch").forEach((n) => n.remove());
  copy.querySelector(".world")?.removeAttribute("transform");
  out.append(...copy.childNodes);
  const xml = new XMLSerializer().serializeToString(out);
  return { blob: new Blob([xml], { type: "image/svg+xml;charset=utf-8" }), b };
}

/** @param {Blob} blob @param {string} name */
export function download(blob, name) {
  const url = URL.createObjectURL(blob);
  const a = h("a", { href: url, download: name });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 30000);
}

/** @param {SVGElement} src @param {Layout} model @param {string} name @param {string} format */
export async function exportMap(src, model, name, format) {
  const file = "callmap-" + name.replace(/[^\w-]/g, "_") + "." + format;
  if (format === "dot") return download(new Blob([dot(model)], { type: "text/plain" }), file);
  const { blob, b } = snapshot(src, model);
  if (format === "svg") return download(blob, file);
  const img = new Image();
  img.src = URL.createObjectURL(blob);
  try {
    await img.decode();
    const canvas = h("canvas");
    const ratio = Math.min(2, 8192 / b.width, 8192 / b.height, Math.sqrt(20000000 / (b.width * b.height)));
    canvas.width = Math.ceil(b.width * ratio);
    canvas.height = Math.ceil(b.height * ratio);
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error("Canvas unavailable");
    ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
    const png = await new Promise((resolve) => canvas.toBlob(resolve));
    if (!png) throw new Error("PNG unavailable");
    download(png, file);
  } finally {
    URL.revokeObjectURL(img.src);
  }
}
