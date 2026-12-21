import test from "node:test";
import assert from "node:assert/strict";
import { binding, describe, report } from "../web/src/traces.ts";
import { matchFrame, readStack, stackBindings } from "../web/src/stack.ts";
import { chooseBindings } from "../web/src/bindings.ts";
import { branches } from "../web/src/routes.ts";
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

test("alternative call sites keep their own evidence, bookmarks and reports", () => {
  const source = { sym: main, file: 2, path: "main.c", line: 18 };
  const invoke = { id: 8, name: "invoke", kind: "function" };
  const evidence = [{ slot, value: tick, path: "main.c", file: 2, line: 21 }];
  const bindings = [{ at: 0, file: 2, path: "main.c", line: 21, evidence }];
  const original = [source, { ...route[0], sym: invoke, bindings }, route[1]];
  const query = new URLSearchParams("binding=1.1.0,1.8,3.1,1.1,1.1&step=1&proof=1");
  const { hops, selected } = chooseBindings(original, query);
  assert.equal(query.get("binding"), "1.1");
  assert.deepEqual([...selected], [[1, 1]]);
  assert.equal(hops[0].line, 21);
  assert.equal(hops[1].receiver, undefined);
  assert.deepEqual(hops[1].evidence, evidence);
  assert.equal(source.line, 18);
  assert.equal(original[1].receiver, table);
  const hash = "#/path/3/7/1";
  const trace = describe(hops, hash + "?" + query);
  assert.match(trace.detail, /main\.c:21/);
  assert.equal(trace.key, hash + "?binding=1.1");
  assert.notEqual(trace.key, describe(original, hash).key);
  assert.match(report(hops), /one of 2 possible call sites/);
  assert.doesNotMatch(report(hops), /main\.c:18|event\.c:27/);
  assert.equal(chooseBindings(original, new URLSearchParams("binding=1.1.0")).hops[0].line, 18);
});

test("a stack can select a callback argument and a separate invocation on one hop", () => {
  const source = { sym: main, file: 2, path: "main.c", line: 18 };
  const invoke = { id: 8, name: "invoke", kind: "function" };
  const evidence = [{ slot, value: tick, path: "main.c", file: 2, line: 21 }];
  const bindings = [
    { at: 0, file: 2, path: "main.c", line: 21, evidence },
    { at: 1, file: 4, path: "ops.c", line: 47, via: slot, evidence: route[0].evidence },
  ];
  const original = [source, { ...route[0], sym: invoke, bindings }, route[1]];
  const picks = stackBindings(original, [21, 47, 15]);
  const query = new URLSearchParams("binding=" + picks);
  const { hops } = chooseBindings(original, query);
  assert.equal(hops[0].line, 21);
  assert.equal(hops[1].line, 47);
  assert.equal(hops[1].evidence, evidence);
  assert.match(report(hops), /2 call sites · 2 arguments/);
  assert.deepEqual(chooseBindings(original, new URLSearchParams("binding=1.1,1.2")).hops, hops);
});

test("switching between direct calls and dispatch tables updates the evidence", () => {
  const bindings = [{ at: 0, file: 2, path: "main.c", line: 32, via: slot, receiver: table,
    element: 2, evidence: route[0].evidence }];
  const original = [{ sym: main, via: null, path: "main.c", line: 27, bindings }, route[1]];
  const { hops } = chooseBindings(original, new URLSearchParams("binding=0.1"));
  assert.equal(binding(hops[0]), "dispatch[2].fire");
  assert.match(report(hops), /may call/);
  assert.doesNotMatch(report(original), /may call/);
  assert.equal(original[0].via, null);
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

test("route tabs point to distinctive functions and ignore common wrappers", () => {
  const start = { sym: main };
  const end = { sym: tick };
  const wrap = { sym: { id: 10, name: "common" } };
  const a = { sym: { id: 11, name: "alpha" } };
  const b = { sym: { id: 12, name: "beta" } };
  assert.deepEqual(branches([[start, wrap, a, end], [start, wrap, b, end]]), ["alpha", "beta"]);
  assert.deepEqual(branches([[start, end], [start, a, end]]), ["", "alpha"]);
});

test("debugger frames keep call lines, repeated functions and numbered order", () => {
  const gdb = '#0  tick (msg="at error.c:10")\n#1  0x1F in tick (n=2) at event.c:30\n#2 main () at main.c:45';
  const frames = readStack(gdb);
  assert.deepEqual(frames.map((f) => f.name), ["main", "tick", "tick"]);
  assert.deepEqual(frames.map((f) => f.line), [45, 30, undefined]);
  assert.deepEqual(readStack(gdb.split("\n").reverse().join("\n")), frames);
  assert.equal(readStack(gdb, "caller")[0].name, "tick");
  const lldb = "* frame #0: 0xa app\x60tick(p=0x03) + 34 at C:\\Test\\EVENT.C:10:3\nframe #1: 0x2 app\x60main + 5";
  const callee = readStack(lldb)[1];
  assert.equal(callee.line, 10);
  assert.equal(matchFrame(callee, [tick]), tick);
  assert.deepEqual(readStack("main -> tick → tick").map((f) => f.name), ["main", "tick", "tick"]);
  assert.deepEqual(readStack("tick\nmain", "callee").map((f) => f.name), ["main", "tick"]);
  assert.equal(readStack("app!main+0x10\ntick () from /opt/libc.so")[0].name, "main");
});

test("stack input rejects malformed or incomplete frames before a lookup", () => {
  for (const input of ["main", "main → → tick", "->main->tick", "main->tick->", "main\ntick@",
                       "main\n??", "#0 tick\n#2 main", "#0 tick\n#0 main", "#0 tick\nmain",
                       "main\ntick (", "main\ntick 12", "main\ntick(foo) x", "a\n".repeat(129)]) {
    assert.throws(() => readStack(input), Error, input);
  }
  assert.equal(readStack("tick\n".repeat(128)).length, 128);
});

test("frame lookup demands a unique case-sensitive function, using the most specific path", () => {
  const other = { ...tick, id: 8, path: "lib/event.c" };
  const results = [tick, other, { ...tick, kind: "global" }, { ...tick, name: "Tick" }];
  assert.throws(() => matchFrame({ name: "tick" }, results), /tick@event.c.*tick@lib\/event.c/);
  assert.throws(() => matchFrame({ name: "tick", file: "event.c" }, results), /Several/);
  assert.throws(() => matchFrame({ name: "TICK" }, results), /No indexed/);
  assert.throws(() => matchFrame(readStack("main -> tick@other/event.c")[1], results), /No indexed/);
  assert.equal(matchFrame(readStack("main\ntick@event.c")[1], results), tick);
  assert.equal(matchFrame(readStack("main\ntick@lib/event.c")[1], results), other);
  assert.equal(matchFrame(readStack("main\ntick () at /src/lib/event.c:9")[1], results), other);
});

test("debug line hints choose a direct site or its callback binding without guessing", () => {
  const first = { sym: main, line: 14, bindings: [{ at: 0, line: 27 }] };
  const second = { sym: tick, line: 22, bindings: [{ at: 0, line: 32 }] };
  assert.equal(stackBindings([first, second], [27, 22]), "0.1");
  assert.equal(stackBindings([first, second], [32, 22]), "1.1");
  assert.equal(stackBindings([first, second], [71, 27]), "");
});
