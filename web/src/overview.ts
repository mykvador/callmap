import type { Hop, Overview, Ranked } from "./api.ts";
import { h } from "./dom.ts";
import { icon } from "./icons.ts";
import { basename, label } from "./names.ts";

const counts = [
  ["file", "files"],
  ["function", "functions"],
  ["struct", "structs"],
  ["union", "unions"],
  ["enum", "enums"],
  ["typedef", "typedefs"],
  ["global", "globals"],
  ["macro", "macros"],
] as const;

const number = new Intl.NumberFormat("en");
const usage = (n: number, unit: string) => number.format(n) + " " + unit + (n === 1 ? "" : "s");
type Preview = (hop: Hop, focus: number) => void;

function examples(paths: Hop[][], preview: Preview) {
  if (!paths.length) return null;
  const panel = h("section", { class: "examples", "aria-label": "Paths in this project" });
  const tabs = h("div", { class: "example-tabs" });
  const body = h("div", { class: "example-body" });
  const more = h("a", { class: "open-example" }, "Open path", icon("arrow", 16));

  const select = (index: number) => {
    for (const [i, b] of [...tabs.children].entries()) b.setAttribute("aria-pressed", String(i === index));
    const hops = paths[index];
    const last = hops[hops.length - 1];
    const pointers = hops.some((h) => h.via);
    const write = hops.some((h) => h.access);
    more.href = `#/path/${hops[0].sym.id}/${last.sym.id}/${Number(pointers)}${write ? "?access=write" : ""}`;
    const targets = hops.map((hop, i) => {
      const name = label(hop.sym, true);
      const place = hop.path ? basename(hop.path) + ":" + hop.line : "External";
      const node = h(
        "button",
        { class: "example-step", disabled: !hop.file, title: "Preview " + name + " in source" },
        h("b", null, name),
        h("small", null, place),
      );
      node.onclick = () => {
        for (const b of targets) b.setAttribute("aria-current", String(b === node));
        preview(hop, hop.via?.id ?? hops[i + 1]?.sym.id ?? hop.sym.id);
      };
      return node;
    });
    body.replaceChildren();
    targets.forEach((node, i) => {
      if (i) {
        const edge = hops[i - 1];
        const kind = edge.via ? "possible" : edge.access ? "write" : "call";
        const text = edge.via ? "may call" : edge.access ? "writes" : "calls";
        body.append(h("span", { class: "example-link " + kind }, h("span", null, text), h("i")));
      }
      body.append(node);
    });
    const active = targets.length - 2;
    if (!matchMedia("(max-width: 699px)").matches) targets[active].click();
  };

  paths.forEach((path, i) => {
    const title = path.some((h) => h.access)
      ? "Field write"
      : path.some((h) => h.via)
        ? "Callback"
        : "Direct calls";
    tabs.append(h("button", { onclick: () => select(i) }, title));
  });
  panel.append(h("div", { class: "example-head" }, tabs, more), body);
  select(0);
  return panel;
}

export function overview(o: Overview, go: (id: number) => void, preview: Preview) {
  const stats = h("dl", { class: "counts" });
  for (const [kind, plural] of counts) {
    const value = o.counts[kind];
    if (!value) continue;
    stats.append(
      h(
        "div",
        null,
        h("dt", null, value === 1 ? plural.slice(0, -1) : plural),
        h("dd", null, number.format(value)),
      ),
    );
  }
  if (stats.childElementCount === 5) stats.classList.add("five");
  const warn = o.broken
    ? h(
        "button",
        { class: "warn", onclick: () => (location.hash = "#/diagnostics") },
        `${o.broken} of ${o.units} translation units have errors. Some links may be missing. `,
        h("b", null, "View diagnostics"),
      )
    : null;

  function list(title: string, items: Ranked[], unit?: string) {
    if (!items.length) return null;
    const rows = h("ol");
    const show = (limit: number) => {
      rows.replaceChildren();
      for (const item of items.slice(0, limit)) {
        const bar = unit ? (100 * item.n) / items[0].n : 0;
        const duplicates = items.filter((other) => other.name === item.name);
        const sameFile = duplicates.some(
          (other) => other.id !== item.id && basename(other.path) === basename(item.path),
        );
        const location = sameFile ? item.path : basename(item.path);
        const note = unit && duplicates.length === 1 ? usage(item.n, unit) : location;
        const button = h(
          "button",
          { class: "go", title: item.path, onclick: () => go(item.id) },
          h("span", { class: "name" }, label(item)),
          h("span", { class: "meta" }, note),
        );
        rows.append(
          h("li", null, h("div", { class: `node k-${item.kind}`, style: "--ratio:" + bar + "%" }, button)),
        );
      }
      if (items.length > 6) {
        const expand = limit === 6;
        rows.append(
          h(
            "li",
            null,
            h(
              "button",
              {
                class: "rank-more",
                "aria-expanded": String(!expand),
                onclick: () => show(expand ? items.length : 6),
              },
              expand ? "Show all " + items.length : "Show less",
              icon(expand ? "down" : "minus", 13),
            ),
          ),
        );
      }
    };
    show(6);
    return h("section", { class: "group" }, h("h3", null, title), rows);
  }

  return h(
    "div",
    { class: "overview" },
    h("div", { class: "eyebrow" }, "Project overview"),
    h("h1", null, o.name ?? o.root),
    h("p", { class: "root" }, o.root),
    stats,
    examples(o.examples, preview),
    warn,
    h(
      "div",
      { class: "lists" },
      list("Entry points", o.entry),
      list("Most called", o.called, "caller"),
      list("Most used structs", o.types, "user"),
    ),
    h(
      "p",
      { class: "start" },
      "Press ",
      h("kbd", null, "/"),
      " to search or ",
      h("kbd", null, "P"),
      " to trace a path.",
    ),
  );
}
