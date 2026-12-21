import { frameCandidates, type Hit, type Hop } from "./api.ts";
import { h } from "./dom.ts";

type Frame = { name: string; file?: string; line?: number; index?: number; qualified?: boolean };

function readFrame(text: string, row: number): Frame {
  const prefix = text.match(/^\s*\*?\s*(?:frame\s+)?#(\d+)\s*:?\s*/i);
  const clean = text.slice(prefix?.[0].length ?? 0).trim();
  const entry = clean
    .replace(/^0x[\da-f]+(?:\s+in)?\s+/i, "")
    .replace(/^[^()\s]+[\x60!]/, "");
  const fn = entry.match(/^([a-zA-Z_]\w*)(?=\s|\(|@|\+|$)/);
  if (!fn) throw new Error("Cannot read frame " + row + ". Use a C function name or name@file.c.");
  const rest = entry.slice(fn[1].length).trim();
  const qualified = rest.startsWith("@");
  const tail = rest.replace(/^\(.*\)(?=\s*(?:\+|at\s|from\s|$))/, "").trim().replace(/^\+\s*(?:0x[\da-f]+|\d+)\s*/i, "");
  const at = qualified ? rest.slice(1).trim() : tail.match(/^at\s+(.+)$/)?.[1];
  if (qualified && !at) throw new Error("Add a file after @ in frame " + row + ".");
  if ((tail && !at && !/^from\s/.test(tail)) || at?.match(/->|→/)) {
    throw new Error("Check frame " + row + ". Put one function on each line.");
  }
  const loc = at?.match(/^(.+?):(\d+)(?::\d+)?$/);
  return {
    name: fn[1],
    qualified,
    file: (loc?.[1] ?? at)?.replaceAll("\\", "/").replace(/^\.\//, ""),
    line: loc ? Number(loc[2]) : undefined,
    index: prefix ? Number(prefix[1]) : undefined,
  };
}

export function readStack(text: string, order = "auto") {
  const input = text.trim();
  const multiline = input.includes("\n") || input.includes("(");
  const rows = multiline ? input.split(/\r?\n/).map((s) => s.trim()).filter(Boolean) : input.split(/\s*(?:->|→)\s*/);
  if (rows.some((row) => !row)) throw new Error("A function name is missing next to an arrow.");
  if (rows.length < 2 || rows.length > 128) throw new Error("Enter 2 to 128 frames.");
  const frames = rows.map((row, i) => readFrame(row, i + 1));
  const numbered = frames.some((f) => f.index !== undefined);
  if (numbered) {
    const delta = frames[1].index! - frames[0].index!;
    if (Math.abs(delta) !== 1 || frames.some((f, i) => f.index !== frames[0].index! + delta * i)) {
      throw new Error("Frame numbers must be consecutive. Check for missing or repeated lines.");
    }
  }
  const reverse = order === "callee" || (order === "auto" && numbered && frames[0].index! < frames[1].index!);
  return reverse ? frames.reverse() : frames;
}

export function matchFrame(frame: Frame, hits: Hit[]): Hit {
  const named = hits.filter((h) => h.name === frame.name && h.kind === "function");
  const file = frame.file;
  let matches = named;
  if (file) {
    const windows = /^[a-z]:\//i.test(file);
    const normalize = (s: string) => windows ? s.toLowerCase() : s;
    const source = normalize(file);
    const absolute = windows || source.startsWith("/");
    const full = named.filter(({ path }) => path &&
      (normalize(path) === source || (absolute && source.endsWith("/" + normalize(path)))),
    );
    if (full.length && (frame.qualified || source.includes("/"))) {
      const longest = Math.max(...full.map((s) => s.path!.length));
      matches = full.filter((s) => s.path!.length === longest);
    } else {
      matches = named.filter(({ path }) => path && (normalize(path) === source || normalize(path).endsWith("/" + source)));
    }
  }
  if (!matches.length) {
    const source = file ? " in " + file : "";
    throw new Error("No indexed function named " + frame.name + source + ". Check the build or shorten the stack.");
  }
  if (matches.length > 1) {
    const examples = matches.slice(0, 2).map((f) => frame.name + "@" + f.path).join(" or ");
    throw new Error("Several functions match " + frame.name + ". Specify a file, for example " + examples + ".");
  }
  return matches[0];
}

export function stackBindings(hops: Hop[], lines: number[]) {
  const picks: string[] = [];
  hops.forEach((hop, i) => {
    if (!hop.bindings) return;
    for (const local of [true, false]) {
      const n = hop.bindings.findIndex((site) =>
        (site.at === i) === local && lines[site.at] === site.line && hops[site.at]?.line !== site.line,
      );
      if (n >= 0) picks.push(i + "." + (n + 1));
    }
  });
  return picks.join(",");
}

export function stackInput(changed: () => void, navigate: (hash: string) => void) {
  const area = h("textarea", {
    rows: 5,
    spellcheck: "false",
    autocomplete: "off",
    "aria-label": "Call stack",
    placeholder: "#0  on_event ()\n#1  dispatch ()\n#2  main ()",
  });
  const order = h(
    "select",
    { "aria-label": "Frame order" },
    h("option", { value: "auto" }, "Detect order"),
    h("option", { value: "caller" }, "Caller first"),
    h("option", { value: "callee" }, "Callee first"),
  );
  const check = h("button", { class: "primary" }, "Check stack");
  const error = h("p", { class: "warn", role: "alert", hidden: true });
  const panel = h(
    "div",
    { class: "stack-input", id: "stack-input" },
    h("p", null, "Paste GDB or LLDB frames, or list functions from caller to callee. Use name@file.c for duplicates."),
    area,
    error,
    h("div", { class: "options" }, order, h("small", null, "Arguments stay in this tab."), check),
  );
  let version = 0;
  function reset() {
    version++;
    check.disabled = false;
    error.hidden = true;
    changed();
  }
  area.oninput = order.onchange = reset;
  area.onkeydown = (e) => {
    e.stopPropagation();
    if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
      e.preventDefault();
      check.click();
    }
  };
  check.onclick = async () => {
    reset();
    const stamp = version;
    check.disabled = true;
    try {
      const frames = readStack(area.value, order.value);
      const names = [...new Set(frames.map((f) => f.name))];
      const found = await frameCandidates(names);
      if (stamp !== version || !panel.isConnected || panel.hidden) return;
      const ids = frames.map((frame) => matchFrame(frame, found).id);
      const params = ["exact=1"];
      if (ids.length > 2) params.push("via=" + ids.slice(1, -1).join(","));
      if (frames.some((f) => f.line)) params.push("lines=" + frames.map((f) => f.line ?? 0).join(","));
      navigate("#/path/" + ids[0] + "/" + ids.at(-1) + "/1?" + params.join("&"));
    } catch (e) {
      if (version !== stamp) return;
      error.textContent = e instanceof Error ? e.message : "Unable to resolve frames.";
      error.hidden = false;
    } finally {
      if (version === stamp) check.disabled = false;
    }
  };
  return {
    panel,
    area,
    reset,
    populate(syms: Hit[], lines: number[]) {
      if (version || area.value) return;
      area.value = syms.map((s, i) => {
        const location = s.path ? "@" + s.path + (lines[i] ? ":" + lines[i] : "") : "";
        return s.name + location;
      }).join("\n");
    },
  };
}
