import test from "node:test";
import assert from "node:assert/strict";
import { layout, curve, width, height } from "../web/src/flow-model.ts";
import { dot } from "../web/src/flow-export.ts";

const sym = (id, name = `func_${id}`) => ({ id, name, kind: "function", path: `${id}.c`, line: 2 });
const item = (id) => ({ sym: sym(id), roles: 4, n: 1 });
function calls(id, ...targets) {
  return {
    symbol: sym(id),
    members: [],
    incoming: [],
    outgoing: [{ key: "callees", items: targets.map(item) }],
  };
}
function graph(symbols, expanded, portrait = false, filter = ["call", "via", "data"]) {
  return layout(
    sym(1),
    new Map(symbols.map((n) => [n.symbol.id, n])),
    new Map(expanded),
    new Map(),
    new Set(filter),
    portrait,
  );
}

test("two calls through different fields preserve their own source links", () => {
  const root = calls(1);
  root.outgoing.push({
    key: "indirect_callees",
    items: [3, 4].map((id) => ({ ...item(id), children: [item(2)] })),
  });
  const n = calls(2);
  n.incoming.push({ key: "indirect_callers", items: [{ ...item(1), via: sym(3) }] });
  const plan = [
    [1, [0, 5]],
    [2, [5, 0]],
  ];
  const model = graph([root, n], plan);
  assert.equal(model.nodes.size, 2);
  assert.deepEqual(
    [...model.links.values()].map((l) => l.edge),
    [3, 4].map((dst) => ({ src: 1, dst, target: 2, holds: false })),
  );
  assert.equal(graph([root, n], plan, false, ["call"]).nodes.size, 1);
});

test("collapse removes orphans without hiding shared targets", () => {
  const symbols = [calls(1, 2, 3), calls(2, 4, 5), calls(3, 4), calls(4, 1)];
  const plan = [1, 2, 3, 4].map((id) => [id, [0, 5]]);
  assert.equal(graph(symbols, plan).nodes.size, 5);
  plan[1][1] = [0, 0];
  const m = graph(symbols, plan);
  assert.equal(m.nodes.size, 4);
  assert.ok(m.nodes.has(4) && !m.nodes.has(5));
  assert.equal(m.links.size, 4);
  plan[0][1] = [0, 0];
  assert.equal(graph(symbols, plan).nodes.size, 1);
});

for (const portrait of [false, true]) {
  test(`cards do not overlap in ${portrait ? "portrait" : "landscape"} layout`, () => {
    const root = calls(1, 2, 3, 4, 5, 6, 7, 8);
    root.incoming.push({ key: "callers", items: [9, 10, 11, 12, 13].map(item) });
    const m = graph(
      [root, calls(2, 14, 15, 16)],
      [
        [1, [5, 5]],
        [2, [0, 3]],
      ],
      portrait,
    );
    assert.equal(m.nodes.get(1).outgoing, 7);
    assert.equal(m.nodes.size, 14);
    for (const a of m.nodes.values())
      for (const b of m.nodes.values()) {
        assert.doesNotMatch(curve(a, b), /NaN|undefined|Infinity/);
        if (a === b) continue;
        assert.ok(Math.abs(a.x - b.x) >= width || Math.abs(a.y - b.y) >= height);
      }
  });
}

test("DOT keeps duplicates distinct and escapes file names", () => {
  const root = calls(1, 2, 3);
  for (const { sym } of root.outgoing[0].items) {
    sym.name = "init";
    sym.path = 'driver "b".c';
  }
  const data = dot(graph([root], [[1, [0, 5]]]));
  assert.ok(data.includes('driver \\"b\\".c'));
  assert.equal((data.match(/n1 -> n[23]/g) ?? []).length, 2);
});

test("a call and taking an address keep separate source filters", () => {
  const n = calls(1, 2);
  n.outgoing.push({ key: "references", items: [{ ...item(2), roles: 32 }] });
  const view = graph([n], [[1, [0, 5]]]);
  assert.deepEqual(
    [...view.links.values()].map((link) => link.edge.mask).sort((a, b) => a - b),
    [4, 32],
  );
});
