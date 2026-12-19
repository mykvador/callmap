// @ts-check
import { h, svg, perFrame } from "./dom.js";
import { access, basename, kindName, label, signature } from "./names.js";

/**
 * @typedef {import("./api.js").Neighborhood} Neighborhood
 * @typedef {import("./api.js").Group} Group
 * @typedef {import("./api.js").Item} Item
 * @typedef {import("./api.js").Sym} Sym
 *
 * @typedef {{ src: number, dst: number, holds: boolean, target?: number }} Edge
 * @typedef {{
 *   go: (id: number) => void,
 *   sites: (edge: Edge, from: Sym, to: Sym, node: HTMLElement) => void,
 *   open: (sym: Sym) => void,
 * }} Actions
 */

// Lists longer than this start folded.
const FOLD = 10;
const FOLD_CHILDREN = 6;

/** How each group is drawn: calls solid, calls through pointers dashed, the rest light. */
const WIRE = {
  callers: "call",
  callees: "call",
  indirect_callers: "indirect",
  indirect_callees: "indirect",
  targets: "indirect",
  implementations: "indirect",
};

/**
 * Which edge a row stands for, so its sites can be fetched. `parent` is the
 * row a nested row sits under.
 *
 * @param {Group} group
 * @param {boolean} incoming
 * @param {Sym} center
 * @param {Item} item
 * @param {Item} [parent]
 * @returns {Edge | null}
 */
export function edgeOf(group, incoming, center, item, parent) {
  const id = item.sym.id;
  if (parent) {
    switch (group.key) {
      case "indirect_callees":
      case "implementations":
        return { src: parent.sym.id, dst: id, holds: true };
      case "types":
        return { src: center.id, dst: id, holds: false };
      case "users":
        return { src: parent.sym.id, dst: id, holds: false };
      default:
        return null;
    }
  }
  switch (group.key) {
    case "indirect_callers":
      return item.via ? { src: id, dst: item.via.id, target:center.id, holds: false } : null;
    case "stored":
      return { src: id, dst: center.id, holds: true };
    case "targets":
      return { src: center.id, dst: id, holds: true };
    case "implementations":
    case "mentions":
      return null;
    default:
      return incoming ? { src: id, dst: center.id, holds: false } : { src: center.id, dst: id, holds: false };
  }
}

export class Graph {
  /**
   * @param {HTMLElement} scroller
   * @param {Actions} actions
   */
  constructor(scroller, actions) {
    this.scroller = scroller;
    this.actions = actions;
    /** @type {HTMLElement | null} */
    this.root = null;
    /** @type {SVGElement | null} */
    this.wires = null;
    /** @type {HTMLElement | null} */
    this.center = null;
    /** @type {{ side: HTMLElement, incoming: boolean, groups: { wire: string, rows: { node: HTMLElement, edge: Edge | null, item: Item }[] }[] }[]} */
    this.sides = [];
    /** @type {Neighborhood | null} */
    this.data = null;
    /** @type {HTMLElement | null} */
    this.lit = null;

    this.redraw = perFrame(() => this.draw());
    scroller.addEventListener("scroll", this.redraw, { passive: true });
    this.resize = new ResizeObserver(this.redraw);
    this.resize.observe(scroller);
    document.fonts?.ready.then(this.redraw);
  }

  /** @param {Neighborhood} n */
  show(n) {
    this.data = n;
    this.lit = null;
    const s = n.symbol;
    this.wires = svg("svg", { class: "wires", "aria-hidden": "true" });
    this.center = this.renderCenter(n);
    this.sides = [];
    const incoming = this.renderSide(n.incoming, true, s);
    const outgoing = this.renderSide(n.outgoing, false, s);

    const lonely =
      n.incoming.length === 0 && n.outgoing.length === 0
        ? h("p", { class: "lonely" }, lonelyText(s))
        : null;

    this.root = h("div", { class: "graph" }, this.wires, incoming, this.center, outgoing, lonely);
    this.resize.disconnect();
    this.resize.observe(this.scroller);
    this.resize.observe(this.root);
    this.scroller.replaceChildren(this.root);
    this.scroller.scrollTop = 0;
    this.scroller.scrollLeft = 0;
    this.draw();
  }

  /** @param {Neighborhood} n */
  renderCenter(n) {
    const s = n.symbol;
    const sig = signature(s);
    let where;
    if (s.path) {
      where = h(
        "button",
        { class: "at", title: "Show in code", onclick: () => this.actions.open(s) },
        s.line && s.kind !== "file" ? `${s.path}:${s.line}` : s.path,
      );
    } else {
      where = h("p", { class: "empty" }, s.external ? "Declared outside the project" : "No location recorded");
    }
    const kind = [s.static ? "static" : "", kindName(s.kind), s.parent ? `in ${s.parent}` : ""].filter(Boolean).join(" ");

    let members = null;
    if (n.members.length) {
      const heading = s.kind === "file" ? "Defines" : s.kind === "enum" ? "Constants" : "Fields";
      members = h(
        "div",
        { class: "members group" },
        h("h3", null, heading, h("span", null, n.members.length)),
        this.list(n.members, null, false, s, Infinity),
      );
    }

    return h(
      "div",
      { class: `center k-${s.kind}` },
      h("div", { class: "kind" }, kind),
      h("h2", null, label(s)),
      sig && sig !== label(s) ? h("p", { class: "sig" }, sig) : null,
      where,
      ["function","field","global"].includes(s.kind) ?
        h("div",{class:"inspect-actions"},
          h("button",{onclick:()=>{location.hash="#/impact/"+s.id+"/3/0";}},"Impact"),
          s.kind==="function" ? h("button",{onclick:()=>{location.hash="#/path/"+s.id;}},"Find path") : null) : null,
      members,
    );
  }

  /**
   * @param {Group[]} groups
   * @param {boolean} incoming
   * @param {Sym} center
   */
  renderSide(groups, incoming, center) {
    const side = h("div", { class: `side ${incoming ? "in" : "out"}` });
    const entry = { side, incoming, groups: /** @type {typeof this.sides[0]["groups"]} */ ([]) };
    for (const g of groups) {
      const wire = WIRE[/** @type {keyof typeof WIRE} */ (g.key)] ?? "use";
      const rows = /** @type {typeof entry.groups[0]["rows"]} */ ([]);
      const total = g.items.length + (g.more ?? 0);
      const el = h(
        "section",
        { class: "group" },
        h("h3", null, g.title, h("span", null, total)),
        this.list(g.items, g, incoming, center, FOLD, rows),
        g.more ? h("p", { class: "note" }, `${g.more} more not shown`) : null,
      );
      side.append(el);
      entry.groups.push({ wire, rows });
    }
    this.sides.push(entry);
    return side;
  }

  /**
   * @param {Item[]} items
   * @param {Group | null} group null for members of the centre symbol
   * @param {boolean} incoming
   * @param {Sym} center
   * @param {number} fold
   * @param {{ node: HTMLElement, edge: Edge | null, item: Item }[]} [rows] collects top-level rows for wiring
   * @param {Item} [parent]
   */
  list(items, group, incoming, center, fold, rows, parent) {
    const ol = h("ol");
    const add = (/** @type {Item[]} */ batch) => {
      for (const item of batch) {
        const edge = group ? edgeOf(group, incoming, center, item, parent) : null;
        const node = this.node(item, edge, group, incoming, center, parent);
        const li = h("li", null, node);
        if (item.children?.length && group) {
          const nested = this.list(item.children, group, incoming, center, FOLD_CHILDREN, undefined, item);
          const ul = h("ul", { class: WIRE[/** @type {keyof typeof WIRE} */ (group.key)] === "indirect" ? "indirect" : "" });
          ul.append(...nested.childNodes);
          li.append(ul);
          if (item.more) li.append(h("p", { class: "note" }, `${item.more} more not shown`));
        }
        ol.append(li);
        if (rows) rows.push({ node, edge, item });
      }
    };
    add(items.slice(0, fold));
    if (items.length > fold) {
      const rest = items.slice(fold);
      const more = h("button", { class: "more" }, `Show all ${items.length}`);
      more.addEventListener("click", () => {
        more.remove();
        add(rest);
        this.redraw();
      });
      ol.append(h("li", null, more));
    }
    return ol;
  }

  /**
   * @param {Item} item
   * @param {Edge | null} edge
   * @param {Group | null} group
   * @param {boolean} incoming
   * @param {Sym} center
   * @param {Item} [parent]
   */
  node(item, edge, group, incoming, center, parent) {
    const s = item.sym;
    let meta = "";
    if (parent || !group) meta = access(item.roles);
    if (!meta && s.path && s.kind !== "file" && !(parent && (s.kind === "field" || s.kind === "enumerator"))) {
      meta = basename(s.path);
    }
    if (s.external) meta = "external";

    const name = [label(s, !parent && group !== null)];
    const via = item.via ? h("small", null, ` via ${label(item.via, true)}`) : null;
    const title = [kindName(s.kind), s.path ? `${s.path}:${s.line ?? ""}` : ""].filter(Boolean).join("  ");

    const node = h(
      "div",
      { class: `node k-${s.kind}` },
      h(
        "button",
        { class: "go", title, onclick: () => this.actions.go(s.id) },
        h("span", { class: "name" }, name, via),
        meta ? h("span", { class: "meta" }, meta) : null,
      ),
    );
    if (edge) {
      const [from, to] = this.ends(edge, item, center, parent);
      node.append(
        h(
          "button",
          {
            class: "count",
            title: item.n === 1 ? "Show where" : `Show all ${item.n} places`,
            onclick: () => this.actions.sites(edge, from, to, node),
          },
          `×${item.n}`,
        ),
      );
    } else if (!group && item.n > 0) {
      node.append(h("span", { class: "count quiet", title: `${item.n} uses` }, `×${item.n}`));
    }
    return node;
  }

  /**
   * The two symbols an edge joins, for describing it.
   * @param {Edge} edge
   * @param {Item} item
   * @param {Sym} center
   * @param {Item} [parent]
   * @returns {[Sym, Sym]}
   */
  ends(edge, item, center, parent) {
    const known = [center, item.sym, parent?.sym, item.via].filter((s) => s !== undefined);
    const find = (/** @type {number} */ id) => /** @type {Sym} */ (known.find((s) => s?.id === id));
    return [find(edge.src), find(edge.dst)];
  }

  /** @param {HTMLElement | null} node */
  light(node) {
    this.lit?.classList.remove("lit");
    this.lit = node;
    node?.classList.add("lit");
  }

  draw() {
    const root = this.root;
    const wires = this.wires;
    const center = this.center;
    if (!root || !wires || !center || !root.isConnected) return;
    if (getComputedStyle(wires).display === "none") return;

    const g = root.getBoundingClientRect();
    const c = center.getBoundingClientRect();
    wires.setAttribute("width", String(g.width));
    wires.setAttribute("height", String(g.height));
    wires.setAttribute("viewBox", `0 0 ${g.width} ${g.height}`);
    wires.replaceChildren(defs());

    for (const { side, incoming, groups } of this.sides) {
      const sr = side.getBoundingClientRect();
      const edge = (incoming ? sr.right : sr.left) - g.left;
      const box = (incoming ? c.left : c.right) - g.left;
      const gap = Math.abs(box - edge);
      const drawn = groups.filter((gr) => gr.rows.some((r) => r.node.isConnected));
      const step = drawn.length > 1 ? Math.min(8, (gap - 20) / (drawn.length - 1)) : 0;
      const dir = incoming ? 1 : -1;

      drawn.forEach((group, i) => {
        const trunk = edge + dir * (drawn.length > 1 ? 10 + i * step : gap / 2);
        const port = Math.min(c.top - g.top + 20 + i * 8, c.bottom - g.top - 8);
        const ys = group.rows
          .filter((r) => r.node.isConnected)
          .map((r) => {
            const b = r.node.getBoundingClientRect();
            return { y: Math.round(b.top + b.height / 2 - g.top) + 0.5, row: r };
          });
        if (!ys.length) return;
        wireGroup(wires, group.wire, incoming, edge, trunk, box, Math.round(port) + 0.5, ys, (row) => {
          if (row.edge) this.actions.sites(row.edge, ...this.ends(row.edge, row.item, /** @type {Neighborhood} */ (this.data).symbol), row.node);
        });
      });
    }
  }
}

/**
 * One group's wiring: a tick from every row to a vertical trunk, and the
 * trunk into the centre box at `port`. The outermost legs and the trunk are
 * one path with rounded corners so dashes stay continuous; inner legs join
 * it at a dot.
 *
 * @template R
 * @param {SVGElement} wires
 * @param {string} kind
 * @param {boolean} incoming
 * @param {number} edge x where rows end
 * @param {number} trunk
 * @param {number} box x of the centre box side
 * @param {number} port
 * @param {{ y: number, row: R }[]} ys
 * @param {(row: R) => void} onpick
 */
function wireGroup(wires, kind, incoming, edge, trunk, box, port, ys, onpick) {
  const cls = kind === "call" ? "" : kind;
  const rowEnd = incoming ? "" : "url(#arrow)";
  const boxEnd = incoming ? "url(#arrow)" : "";
  const top = Math.min(port, ys[0].y);
  const bottom = Math.max(port, ys[ys.length - 1].y);

  /** @type {{ y: number, to: number, end: string }[]} */
  const stops = ys.map(({ y }) => ({ y, to: edge, end: rowEnd }));
  stops.push({ y: port, to: box, end: boxEnd });
  stops.sort((a, b) => a.y - b.y || (a.to === box ? 1 : -1));
  const first = stops[0];
  const last = stops[stops.length - 1];

  if (top === bottom) {
    // Everything on one line: a straight wire from the row to the box.
    const p = svg("path", { d: `M${edge} ${port}H${box}`, class: cls });
    if (incoming) p.setAttribute("marker-end", boxEnd);
    else p.setAttribute("marker-start", rowEnd);
    wires.append(p);
  } else {
    const p = svg("path", { d: corners([[first.to, first.y], [trunk, first.y], [trunk, last.y], [last.to, last.y]]), class: cls });
    if (first.end) p.setAttribute("marker-start", first.end);
    if (last.end) p.setAttribute("marker-end", last.end);
    wires.append(p);
    for (const s of stops.slice(1, -1)) {
      const leg = svg("path", { d: `M${trunk} ${s.y}H${s.to}`, class: cls });
      if (s.end) leg.setAttribute("marker-end", s.end);
      wires.append(leg, svg("circle", { cx: trunk, cy: s.y, r: 2, class: cls }));
    }
  }

  for (const { y, row } of ys) {
    const hit = svg("path", { d: `M${edge} ${y}H${trunk}`, class: "hit" });
    hit.addEventListener("click", () => onpick(row));
    wires.append(hit);
  }
}

/**
 * Orthogonal polyline with its corners rounded.
 * @param {[number, number][]} pts
 */
function corners(pts) {
  const r = 4;
  let d = `M${pts[0][0]} ${pts[0][1]}`;
  for (let i = 1; i < pts.length - 1; i++) {
    const [px, py] = pts[i - 1];
    const [x, y] = pts[i];
    const [nx, ny] = pts[i + 1];
    const inLen = Math.hypot(x - px, y - py);
    const outLen = Math.hypot(nx - x, ny - y);
    const k = Math.min(r, inLen / 2, outLen / 2);
    if (k < 0.5) {
      d += `L${x} ${y}`;
      continue;
    }
    const ax = x - (Math.sign(x - px) * k);
    const ay = y - (Math.sign(y - py) * k);
    const bx = x + (Math.sign(nx - x) * k);
    const by = y + (Math.sign(ny - y) * k);
    d += `L${ax} ${ay}Q${x} ${y} ${bx} ${by}`;
  }
  const [lx, ly] = pts[pts.length - 1];
  return `${d}L${lx} ${ly}`;
}

function defs() {
  const marker = svg("marker", {
    id: "arrow",
    viewBox: "0 0 6 6",
    refX: 6,
    refY: 3,
    markerWidth: 6,
    markerHeight: 6,
    markerUnits: "userSpaceOnUse",
    orient: "auto-start-reverse",
  });
  marker.append(svg("path", { d: "M0 0L6 3L0 6z" }));
  const d = svg("defs");
  d.append(marker);
  return d;
}

/** @param {Sym} s */
function lonelyText(s) {
  if (s.external) return "Nothing in the project calls or uses this.";
  switch (s.kind) {
    case "function":
      return "No calls in or out, and nothing takes its address.";
    case "macro":
      return "Not expanded anywhere in the indexed code.";
    default:
      return "Nothing in the indexed code refers to this.";
  }
}
