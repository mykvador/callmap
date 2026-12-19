// @ts-check
import { svg } from "./dom.js";
import { access, basename, kindName, label, signature } from "./names.js";
import { curve, height, width, port as connector } from "./flow-model.js";

/**
 * @typedef {import("./flow-model.js").Layout} Layout
 * @typedef {import("./flow-model.js").Vertex} Vertex
 * @typedef {import("./flow-model.js").Link} Link
 * @typedef {import("./flow-model.js").Expansion} Expansion
 */

/** @param {string} content @param {number} x @param {number} y @param {string} cls */
function text(content, x, y, cls) {
  const t = svg("text", { x, y, class: cls });
  t.textContent = content;
  return t;
}

/** @param {string} value */
function title(value) {
  const t = svg("title");
  t.textContent = value;
  return t;
}

/** @param {string} s @param {number} max */
const trim = (s, max) => (s.length > max ? s.slice(0, max - 1) + "…" : s);

export function arrows() {
  const defs = svg("defs");
  for (const kind of ["call", "via", "data"]) {
    const marker = svg("marker", {
      id: "arr-" + kind,
      viewBox: "0 0 10 10",
      refX: 9,
      refY: 5,
      markerWidth: 10,
      markerHeight: 10,
      markerUnits: "userSpaceOnUse",
      orient: "auto",
    });
    marker.append(svg("path", { d: "M0 0L10 5 0 10 2.5 5Z", class: "tip " + kind }));
    defs.append(marker);
  }
  return defs;
}

const glyphs = {
  function: "ƒ",
  struct: "{}",
  union: "{}",
  enum: "E",
  field: ".",
  enumerator: "e",
  macro: "#",
  file: "C",
  global: "G",
  typedef: "T",
  param: "p",
  local: "v",
};

/** @param {Vertex} node @param {boolean} root @param {Expansion} expanded */
export function card(node, root, expanded) {
  const { sym: s, x, y } = node;
  const name = label(s, true);
  const source = s.path
    ? basename(s.path) + (s.line && s.kind !== "file" ? ":" + s.line : "")
    : s.external
      ? "external"
      : "no definition";
  const group = svg("g", {
    class: "vertex k-" + s.kind + (root ? " root" : ""),
    "data-id": s.id,
    transform: `translate(${x} ${y})`,
  });
  const box = svg("g", {
    class: "card",
    role: "button",
    tabindex: 0,
    "aria-label": `${name}, ${source}. ${root ? "Open definition" : "Open symbol"}`,
  });
  const top = -height / 2,
    left = -width / 2;
  box.append(
    title([signature(s) || name, s.path && s.path + (s.line ? ":" + s.line : "")].filter(Boolean).join("\n")),
    svg("rect", { x: left, y: top, width, height, rx: 11, class: "face" }),
    svg("rect", { x: left + 16, y: top + 12, width: 21, height: 20, rx: 6, class: "badge" }),
    text(glyphs[s.kind], left + 26.5, top + 27, "glyph"),
    text((s.static ? "static " : "") + kindName(s.kind), left + 44, top + 26, "kind-text"),
    text(trim(name, 20), left + 16, top + 49, "node-name"),
    text(trim(source, 25), left + 16, top + 65, "source"),
  );
  const menu = svg("g", {
    role: "button",
    tabindex: 0,
    class: "node-menu",
    "aria-label": "Actions for " + name,
    transform: `translate(${width / 2 - 26} ${top + 21})`,
  });
  menu.append(
    title("Actions"),
    svg("rect", { x: -13, y: -11, width: 26, height: 22, rx: 5 }),
    ...[-5, 0, 5].map((cx) => svg("circle", { cx, cy: 0, r: 1.5 })),
  );
  group.append(box, menu);
  for (const side of [0, 1]) {
    const count = side ? node.outgoing : node.incoming;
    const limit = expanded.get(s.id)?.[side] ?? 0;
    if (!count) continue;
    const more = limit > 0 && count > limit;
    const action = more ? "Show more" : limit ? "Collapse" : "Expand";
    const hint =
      action + (side ? " outgoing" : " incoming") + " links for " + name + (count > 0 ? ` (${count})` : "");
    const pos = connector(node, side);
    const port = svg("g", {
      role: "button",
      tabindex: 0,
      class: "port" + (limit ? " open" : ""),
      transform: `translate(${pos.x} ${pos.y})`,
      "data-side": side,
      "aria-label": hint,
    });
    port.append(
      title(hint),
      svg("circle", { r: 10 }),
      svg("path", { d: limit && !more ? "M-4 0H4" : "M-4 0H4M0 -4V4" }),
    );
    if (more) {
      const hidden = count - limit;
      const t = text(hidden > 99 ? "99+" : "+" + hidden, pos.x > 0 ? -13 : 13, pos.y > 0 ? -11 : 25, "additional");
      t.setAttribute("text-anchor", pos.x > 0 ? "end" : "start");
      port.append(t);
    }
    group.append(port);
  }
  return group;
}

/** @param {Link} link */
export function relation(link) {
  if (link.via) return "via " + label(link.via, true);
  if (link.kind === "data") return access(link.roles) || link.text;
  return link.text;
}

/** @param {Link} link @param {string} key */
export function wire(link, key) {
  const name = `${label(link.src, true)} → ${label(link.dst, true)} · ${relation(link)}`;
  const g = svg("g", {
    class: "arc " + link.kind,
    "data-key": key,
    role: "button",
    tabindex: 0,
    "aria-label": name,
  });
  g.append(
    title(name),
    svg("path", { class: "stroke", "marker-end": `url(#arr-${link.kind})` }),
    svg("path", { class: "catch" }),
  );
  return g;
}

/** @param {Layout} model @param {Map<string, SVGElement>} paths */
export function positionWires(model, paths) {
  /** @type {Map<string,string[]>} */
  const pairs = new Map();
  for (const [key, l] of model.links) {
    const pair = [l.src.id, l.dst.id].sort().join("-");
    const all = pairs.get(pair) ?? [];
    all.push(key);
    pairs.set(pair, all);
  }
  for (const keys of pairs.values()) {
    keys.forEach((key, i) => {
      const link = model.links.get(key);
      if (!link) return;
      const a = model.nodes.get(link.src.id),
        b = model.nodes.get(link.dst.id);
      if (!a || !b) return;
      const sep = keys.length > 1 ? Math.min(15, 46 / (keys.length - 1)) : 0;
      const d = curve(a, b, (i - (keys.length - 1) / 2) * sep);
      paths
        .get(key)
        ?.querySelectorAll("path")
        .forEach((p) => p.setAttribute("d", d));
    });
  }
}
