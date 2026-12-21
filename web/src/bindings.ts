import type { Assignment, Hop } from "./api.ts";
import { h } from "./dom.ts";
import { basename, label } from "./names.ts";

function siteName(hop: Hop, evidence: Assignment[]) {
  const match = evidence.find((e) => e.file === hop.file && e.line === hop.line);
  const value = match ? " · " + label(match.value, true) : "";
  return label(hop.sym) + " · " + basename(hop.path) + ":" + hop.line + value;
}

export function chooseBindings(route: Hop[], query: URLSearchParams) {
  const hops = route.map((hop) => ({ ...hop }));
  const selected = new Map<number, number>();
  for (const token of query.get("binding")?.split(",") ?? []) {
    if (!/^\d+\.[1-9]\d*$/.test(token)) continue;
    const [index, n] = token.split(".").map(Number);
    const hop = hops[index];
    const choice = hop?.bindings?.[n - 1];
    if (!choice || selected.has(index) || !hops[choice.at]) continue;
    const { file, line, path, evidence, receiver } = choice;
    Object.assign(hops[choice.at], { file, line, path });
    Object.assign(hop, { evidence, receiver });
    selected.set(index, n);
  }

  function writeSelection() {
    const ids = [...selected].sort(([a], [b]) => a - b).map(([i, v]) => i + "." + v);
    if (ids.length) query.set("binding", ids.join(","));
    else query.delete("binding");
  }
  writeSelection();

  function picker(index: number, refresh: () => void) {
    const hop = route[index];
    if (!hop.bindings?.length) return null;
    const entries = hop.bindings;
    const initial = entries[0].at;
    const select = h(
      "select",
      { "aria-label": "Call site for " + label(hop.sym) },
      h("option", { value: 0 }, siteName(route[initial], hop.evidence ?? [])),
      entries.map((choice, i) =>
        h("option", { value: i + 1 }, siteName({ ...route[choice.at], ...choice }, choice.evidence)),
      ),
    );
    select.value = String(selected.get(index) ?? 0);
    select.onchange = () => {
      const n = Number(select.value);
      const at = entries[n - 1]?.at ?? initial;
      query.delete("lines");
      if (n) selected.set(index, n);
      else selected.delete(index);
      writeSelection();
      query.set("step", String(at));
      query.delete("proof");
      refresh();
    };
    const count = entries.length + 1 + (hop.more_bindings ? "+" : "");
    return h("label", { class: "binding-picker" }, hop.via ? "Call site" : count + " call sites", select);
  }
  return { hops, picker, selected };
}
