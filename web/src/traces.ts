import type { Hop } from "./api.ts";
import { access, label } from "./names.ts";

export type Trace = {
  key: string;
  hash: string;
  name: string;
  detail: string;
};

export function binding(hop: Hop) {
  if (!hop.via) return "";
  if (!hop.receiver) return "Possible via " + label(hop.via, true);
  const index = hop.element == null ? "" : "[" + hop.element + "]";
  const member = hop.via.id === hop.receiver.id ? "" : "." + hop.via.name;
  return hop.receiver.name + index + member;
}

export function describe(path: Hop[], hash: string): Trace {
  const [route, params] = hash.split("?");
  const options = new URLSearchParams(params);
  options.delete("step");
  options.delete("proof");
  if (!Number(options.get("route"))) options.delete("route");
  options.sort();
  const first = path[0].sym;
  const last = path[path.length - 1].sym;
  const distance = path.length - 1;
  const notes = [distance + (distance === 1 ? " step" : " steps")];
  if (path.some((hop) => hop.via)) notes.push("possible");
  if (options.get("exact") === "1") {
    notes.push("stack");
  } else if (options.has("via")) {
    const stops = options
      .get("via")!
      .split(",")
      .map((id) => path.find((hop) => hop.sym.id === Number(id))?.sym.name);
    notes.push("via " + stops.filter(Boolean).join(" → "));
  }
  if (options.has("binding")) {
    for (const entry of options.get("binding")!.split(",")) {
      const [step, n] = entry.split(".").map(Number);
      const choice = path[step]?.bindings?.[n - 1];
      if (choice) notes.push(choice.path + ":" + choice.line);
    }
  }
  if (options.has("access")) notes.push(options.get("access")!);
  if (options.has("route")) notes.push("path " + (Number(options.get("route")) + 1));
  if (first.path) notes.push(first.path);
  return {
    key: route + (options.size ? "?" + options : ""),
    hash,
    name: label(first, true) + " → " + label(last, true),
    detail: notes.join(" · "),
  };
}

export function siteCounts(hop: Hop, index: number) {
  const entries = hop.bindings ?? [];
  const calls = entries.filter((site) => site.at === index).length;
  const args = entries.length - calls;
  const count = (n: number) => (n + 1) + (hop.more_bindings ? "+" : "");
  if (calls && args) return count(calls) + " call sites · " + count(args) + " arguments";
  const possible = hop.via || entries.some((site) => site.via);
  return count(entries.length) + (possible ? " possible call sites" : " direct call sites");
}

export function report(path: Hop[]) {
  const code = (text: string) => {
    const fence = "`".repeat(1 + Math.max(0, ...(text.match(/`+/g) || []).map((x) => x.length)));
    return fence + " " + text.replace(/[\r\n]/g, " ") + " " + fence;
  };
  const symbol = (hop: Hop) => code(label(hop.sym, true));
  const lines = ["# " + symbol(path[0]) + " → " + symbol(path[path.length - 1]), ""];
  if (path.some((h) => h.via)) {
    lines.push("Possible static path. Pointer targets depend on runtime state.", "");
  }
  path.forEach((hop, i) => {
    const place = hop.path ? code(hop.path + ":" + hop.line) : "external";
    const next = path[i + 1];
    let action = "";
    if (next) {
      if (hop.via)
        action = " may call " + symbol(next) + " via " + code(binding(hop).replace(/^Possible via /, ""));
      else if (hop.access) action = " " + (access(hop.access) || "calls") + " " + symbol(next);
      else action = " calls " + symbol(next);
    }
    lines.push(i + 1 + ". " + symbol(hop) + action + " at " + place);
    if (hop.bindings?.length) {
      lines.push("   - Showing one of " + siteCounts(hop, i) + ".");
    }
    for (const e of hop.evidence ?? []) {
      lines.push(
        "   - " +
          code(label(e.slot, true) + " ← " + label(e.value, true)) +
          " at " +
          code(e.path + ":" + e.line),
      );
    }
  });
  return lines.join("\n") + "\n";
}

export class Traces {
  private storage = "";
  private saved = new Map<string, Trace>();
  last?: Trace;

  load(generation: string) {
    this.storage = "callmap.paths." + generation;
    this.saved.clear();
    this.last = undefined;
    try {
      const traces: Trace[] = JSON.parse(localStorage.getItem(this.storage) ?? "[]");
      for (const trace of traces) {
        if (trace.hash.startsWith("#/path/")) this.saved.set(trace.key, trace);
      }
      const last = JSON.parse(sessionStorage.getItem(this.storage) ?? "null");
      if (last?.hash?.startsWith("#/path/")) this.last = last;
    } catch {}
  }

  visit(trace?: Trace) {
    this.last = trace;
    try {
      if (trace) sessionStorage.setItem(this.storage, JSON.stringify(trace));
      else sessionStorage.removeItem(this.storage);
    } catch {}
  }

  list() {
    return [...this.saved.values()].reverse();
  }

  has(trace: Trace) {
    return this.saved.has(trace.key);
  }

  toggle(trace: Trace) {
    if (!this.saved.delete(trace.key)) this.saved.set(trace.key, trace);
    try {
      localStorage.setItem(this.storage, JSON.stringify([...this.saved.values()]));
      return true;
    } catch {
      return false;
    }
  }
}
