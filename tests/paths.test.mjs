import test from "node:test";
import assert from "node:assert/strict";
import { binding, describe, report } from "../web/src/traces.ts";
import { matches } from "../web/src/find.ts";

const main = { name: "main", id: 3, path: "main.c", kind: "function" };
const tick = { name: "tick", id: 7, path: "event.c", kind: "function" };
const slot = { name: "fire", id: 10, parent: "ops", kind: "field" };
const table = { name: "dispatch", id: 13, kind: "global" };
const route = [
  {
    sym: main,
    via: slot,
    receiver: table,
    element: 0,
    path: "main.c",
    line: 45,
    evidence: [{ slot, value: tick, path: "event.c", line: 27 }],
  },
  { sym: tick, path: "event.c", line: 15 },
];

test("path bookmarks distinguish filters and alternatives but keep the selected step", () => {
  const hash = "#/path/3/7/1?route=1&skip=8,9&step=1";
  const trace = describe(route, hash);
  assert.equal(trace.name, "main → tick");
  assert.equal(trace.hash, hash);
  assert.equal(trace.key, describe(route, "#/path/3/7/1?skip=8,9&route=1").key);
  assert.notEqual(trace.key, describe(route, "#/path/3/7/1?route=0&skip=8,9").key);
  assert.notEqual(trace.key, describe(route, "#/path/3/7/1?route=1").key);
});

test("bookmarks keep the required route and describe its stops", () => {
  const stop = { sym: { id: 9, name: "invoke", kind: "function" } };
  const trace = describe([route[0], stop, route[1]], "#/path/3/7/1?via=9&step=1");
  assert.match(trace.detail, /via invoke/);
  assert.notEqual(trace.key, describe(route, "#/path/3/7/1").key);
});

test("a report keeps table indexes, uncertainty and assignment evidence", () => {
  assert.equal(binding(route[0]), "dispatch[0].fire");
  assert.equal(binding({ ...route[0], via: table }), "dispatch[0]");
  const text = report(route);
  assert.match(text, /may call/);
  assert.match(text, /ops\.fire ← tick/);
  assert.match(text, /event\.c:27/);
  assert.match(text, /main\.c:45/);
  const field = report([{ sym: main, access: 16 }, { sym: slot }]);
  assert.match(field, /writes/);
  assert.match(field, /ops\.fire/);
  assert.doesNotMatch(field, /may call/);
});

test("source search treats C operators literally and uses UTF-16 offsets", () => {
  const source = "🌒\r\np->A[0]++;\nP->a[0]++;";
  assert.deepEqual(matches(source, "p->A[0]++", false), [
    { start: 4, end: 13, line: 2 },
    { start: 15, end: 24, line: 3 },
  ]);
  assert.equal(matches(source, "p->A[0]++", true).length, 1);
  assert.deepEqual(matches(source, "", true), []);
});
