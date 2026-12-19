import type { Neighborhood, Sym } from "./api.ts";
import type { Edge } from "./graph.ts";
import { edgeOf } from "./graph.ts";

export type Relation = "call" | "via" | "data";

export type Link = {
  src: Sym;
  dst: Sym;
  kind: Relation;
  edge: Edge | null;
  text: string;
  via?: Sym;
  roles: number;
};

export type Point = {
  x: number;
  y: number;
};

export type Vertex = Point & {
  sym: Sym;
  col: number;
  portrait: boolean;
  incoming: number;
  outgoing: number;
};

export type Expansion = Map<number, [number, number]>;

export type Layout = ReturnType<typeof layout>;
export const width = 206,
  height = 76,
  dx = 305,
  dy = 105,
  batch = 5;

export function neighbors(n: Neighborhood, incoming: boolean) {
  const center = n.symbol;
  const links: Link[] = [];
  for (const group of incoming ? n.incoming : n.outgoing) {
    for (const item of group.items) {
      const other = item.sym;
      if (group.key === "indirect_callees" && item.children?.length) {
        for (const { sym: dst } of item.children) {
          const edge = { src: center.id, dst: other.id, target: dst.id, holds: false };
          links.push({ src: center, dst, kind: "via", edge, text: "Possible call", via: other, roles: 0 });
        }
        continue;
      }
      const pointer = ["indirect_callers", "indirect_callees", "targets", "stored", "implementations"].includes(
        group.key,
      );
      const call = group.key === "callers" || group.key === "callees";
      const edge = edgeOf(group, incoming, center, item);
      const kind = pointer ? "via" : call ? "call" : "data";
      links.push({
        src: incoming ? other : center,
        dst: incoming ? center : other,
        kind,
        edge,
        via: item.via,
        roles: item.roles,
        text: call ? "Calls" : item.via ? "Possible call" : group.title,
      });
    }
  }
  if (!incoming) {
    for (const { sym } of n.members) {
      links.push({ src: center, dst: sym, kind: "data", edge: null, roles: 0, text: "Defines" });
    }
  }
  return links;
}
export const linkKey = ({ src, dst, kind, via }: Link) => [src.id, dst.id, kind, via?.id].join("/");

export function layout(
  root: Sym,
  known: Map<number, Neighborhood>,
  expanded: Expansion,
  moved: Map<number, Point>,
  visible: Set<Relation>,
  portrait: boolean = false,
) {
  const nodes: Map<number, Vertex> = new Map();
  const links: Map<string, Link> = new Map();
  const columns: Map<number, Vertex[]> = new Map();
  function insert(sym: Sym, col: number) {
    if (nodes.has(sym.id)) return;
    const node = { sym, col, portrait, x: col * dx, y: 0, incoming: -1, outgoing: -1 };
    nodes.set(sym.id, node);
    const column = columns.get(col) ?? [];
    column.push(node);
    columns.set(col, column);
  }

  insert(root, 0);
  for (const node of nodes.values()) {
    const id = node.sym.id;
    const n = known.get(id);
    if (!n) continue;
    for (const incoming of [true, false]) {
      const limit = expanded.get(id)?.[incoming ? 0 : 1] ?? 0;
      const distinct = new Set();
      for (const link of neighbors(n, incoming)) {
        if (!visible.has(link.kind)) continue;
        const other = incoming ? link.src : link.dst;
        distinct.add(other.id);
        if (distinct.size > limit) continue;
        insert(other, node.col + (incoming ? -1 : 1));
        links.set(linkKey(link), link);
      }
      node[incoming ? "incoming" : "outgoing"] = distinct.size;
    }
  }
  for (const [col, column] of columns) {
    for (const [index, node] of column.entries()) {
      const rank = col ? index - (column.length - 1) / 2 : Math.ceil(index / 2) * (index % 2 ? 1 : -1);
      node.y = dy * rank;
      if (!portrait) Object.assign(node, moved.get(node.sym.id));
    }
  }
  if (portrait) {
    const anchors = columns.get(0) ?? [];
    for (const [i, node] of anchors.entries()) {
      node.x = 0;
      node.y = dy * i;
    }
    for (const side of [-1, 1]) {
      let row = side < 0 ? -1 : anchors.length;
      for (let col = side; columns.has(col); col += side) {
        const column = columns.get(col) ?? [];
        for (const [i, node] of column.entries()) {
          const last = i === column.length - 1;
          node.x = i % 2 === 1 ? 132 : last ? 0 : -132;
          node.y = dy * row;
          if (i % 2 === 1 || last) row += side;
        }
      }
    }
    for (const node of nodes.values()) Object.assign(node, moved.get(node.sym.id));
  }
  return { nodes, links };
}

export function bounds(model: Layout) {
  let left = Infinity,
    top = Infinity,
    right = -Infinity,
    bottom = -Infinity;
  for (const { x, y } of model.nodes.values()) {
    left = Math.min(left, x - width / 2 - 23);
    top = Math.min(top, y - height / 2 - 22);
    right = Math.max(right, x + width / 2 + 23);
    bottom = Math.max(bottom, y + height / 2 + 22);
  }
  return { left, top, width: right - left, height: bottom - top };
}

export function port(node: Vertex, side: number) {
  const sign = side ? 1 : -1;
  if (!node.portrait) return { x: (sign * width) / 2, y: 0 };
  if (node.col && Math.abs(node.x) > 70) {
    return { x: (Math.sign(node.x * node.col) * sign * width) / 2, y: 0 };
  }
  return { x: 0, y: (sign * height) / 2 };
}

export function curve(a: Vertex, b: Vertex, offset: number = 0) {
  if (a === b) {
    return `M${a.x - 40} ${a.y - height / 2}c-24 -40 104 -40 80 -1`;
  }
  if (a.portrait) {
    const p = port(a, 1),
      q = port(b, 0);
    const x1 = a.x + p.x + Math.sign(p.x) * 10 + (p.y ? offset : 0);
    const y1 = a.y + p.y + Math.sign(p.y) * 10 + (p.x ? offset : 0);
    const x2 = b.x + q.x + Math.sign(q.x) * 12 + (q.y ? offset : 0);
    const y2 = b.y + q.y + Math.sign(q.y) * 12 + (q.x ? offset : 0);
    const mid = offset;
    const exit = p.x ? "h" + Math.sign(p.x) * 13 + "V" + (y1 + dy / 2) + "H" + mid : "H" + mid;
    const enter = q.x ? "V" + y2 + "H" + x2 : "H" + x2 + "V" + y2;
    return "M" + x1 + " " + y1 + exit + enter;
  }
  if (Math.abs(b.x - a.x) < width + 42) {
    const sign = a.y <= b.y ? 1 : -1;
    const start = a.y + (sign * height) / 2,
      end = b.y - sign * (height / 2 + 2);
    const mid = (start + end) / 2;
    return `M${a.x + offset} ${start}C${a.x + offset} ${mid} ${b.x + offset} ${mid} ${b.x + offset} ${end}`;
  }
  const sign = b.x > a.x ? 1 : -1;
  const start = a.x + sign * (width / 2 + 10),
    end = b.x - sign * (width / 2 + 13);
  const mid = (start + end) / 2;
  return `M${start} ${a.y + offset}C${mid} ${a.y + offset} ${mid} ${b.y + offset} ${end} ${b.y + offset}`;
}
