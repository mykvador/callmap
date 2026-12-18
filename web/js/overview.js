// @ts-check
import { h } from "./dom.js";
import { label } from "./names.js";

/** @typedef {import("./api.js").Overview} Overview */
/** @typedef {import("./api.js").Ranked} Ranked */

/** Counts in the order people think about a C codebase, with their plurals. */
const COUNTS = /** @type {const} */ ([
  ["file", "files"],
  ["function", "functions"],
  ["struct", "structs"],
  ["union", "unions"],
  ["enum", "enums"],
  ["typedef", "typedefs"],
  ["global", "globals"],
  ["macro", "macros"],
]);

/**
 * @param {Overview} o
 * @param {(id: number) => void} go
 */
export function overview(o, go) {
  const n = new Intl.NumberFormat("en");
  const counts = h("dl", { class: "counts" });
  for (const [kind, plural] of COUNTS) {
    const value = o.counts[kind];
    if (!value) continue;
    counts.append(h("div", null, h("dt", null, plural), h("dd", null, n.format(value))));
  }

  const warn =
    o.broken > 0
      ? h(
          "p",
          { class: "warn" },
          `${o.broken} of ${o.units} translation units had errors, so some calls in them may be missing. `,
          "A compile_commands.json from the real build fixes most of these.",
        )
      : null;

  /**
   * @param {string} title
   * @param {Ranked[]} items
   * @param {(r: Ranked) => string} meta
   */
  const list = (title, items, meta) =>
    items.length
      ? h(
          "section",
          { class: "group" },
          h("h3", null, title),
          h(
            "ol",
            null,
            items.map((r) =>
              h(
                "li",
                null,
                h(
                  "div",
                  { class: `node k-${r.kind}` },
                  h(
                    "button",
                    { class: "go", onclick: () => go(r.id) },
                    h("span", { class: "name" }, label(r)),
                    meta(r) ? h("span", { class: "meta" }, meta(r)) : null,
                  ),
                ),
              ),
            ),
          ),
        )
      : null;

  return h(
    "div",
    { class: "overview" },
    h("h1", null, o.name ?? o.root),
    h("p", { class: "root" }, o.root),
    counts,
    warn,
    h(
      "div",
      { class: "lists" },
      list("Entry points", o.entry, () => ""),
      list("Called most", o.called, (r) => `${n.format(r.n)} callers`),
      list("Structs used by most functions", o.types, (r) => `${n.format(r.n)} users`),
    ),
    h(
      "p",
      { class: "start" },
      "Press / to find a function, struct or macro by name, or open a file from the list.",
    ),
  );
}
