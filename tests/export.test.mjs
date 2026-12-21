import test from "node:test";
import assert from "node:assert/strict";
import { itinerary, collectExcerpts } from "../web/src/export-path.ts";

const target = { name: "handler", kind: "field", parent: "ops" };
const callback = { name: "tick", kind: "function" };
const route = [
  {
    sym: { name: "main", kind: "function" }, via: target, path: "src/main.c", file: 1, line: 12,
    evidence: [{ slot: target, value: callback, path: "src/main.c", file: 1, line: 2 }],
  },
  { sym: callback, path: "C:\\work\\example\\tick.c", file: 2, line: 24 },
];

test("an offline path preserves callback assignments and omits absolute directories", () => {
  const steps = itinerary(route);
  assert.deepEqual(steps.map((s) => s.title), ["main", "ops.handler", "tick"]);
  assert.equal(steps[0].detail, "Possible via ops.handler → tick");
  assert.equal(steps[1].detail, "assigned tick");
  assert.equal(steps[1].proof, true);
  assert.equal(steps[2].path, "tick.c");
  assert.ok(steps.every((s) => !s.excerpt));
  const write = itinerary([
    { ...route[0], via: null, access: 24, evidence: [], path: "/home/me/program.c" },
    { sym: target, file: null, line: null },
  ]);
  assert.equal(write[0].detail, "reads, writes ops.handler");
  assert.equal(write[0].path, "program.c");
  assert.equal(write[1].path, "External");
});

test("excerpts stay within six lines, fetching each file once", async () => {
  const steps = itinerary(route);
  const reads = [];
  const lines = Array.from({ length: 24 }, (_, i) => String(i + 1));
  lines[6] = "x".repeat(900);
  await collectExcerpts(steps, async (id) => {
    reads.push(id);
    return { stale: false, text: lines.join("\r\n") };
  });
  assert.deepEqual(reads, [1, 2]);
  assert.deepEqual(steps.map((s) => [s.excerpt.start, s.excerpt.lines.length]), [[6, 13], [1, 8], [18, 7]]);
  assert.equal(steps[0].excerpt.lines[1], "x".repeat(512) + "…");
  assert.equal(steps[0].excerpt.lines[6], "12");
});

test("stale and missing lines cannot be attached to a path", async () => {
  await assert.rejects(collectExcerpts(itinerary(route), async () => ({ stale: true, text: "" })), /changed/);
  await assert.rejects(collectExcerpts(itinerary(route), async () => ({ stale: false, text: "x" })), /outside/);
});
