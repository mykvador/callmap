import type { Assignment, Hop } from "./api.ts";
import { h } from "./dom.ts";
import { basename, label } from "./names.ts";
import { binding } from "./traces.ts";

function siteName(hop: Hop, evidence: Assignment[]) {
  const match = evidence.find((e) => e.file === hop.file && e.line === hop.line);
  const value = match ? label(match.value, true) : binding(hop).replace(/^Possible via /, "");
  return label(hop.sym) + " · " + basename(hop.path) + ":" + hop.line + (value ? " · " + value : "");
}

export function chooseBindings(route: Hop[], query: URLSearchParams) {
  const hops = route.map((hop) => ({ ...hop }));
  const sites = new Map<number, number>();
  const args = new Map<number, number>();
  for (const token of query.get("binding")?.split(",") ?? []) {
    if (!/^\d+\.[1-9]\d*$/.test(token)) continue;
    const [index, n] = token.split(".").map(Number);
    const choice = hops[index]?.bindings?.[n - 1];
    if (!choice || !hops[choice.at]) continue;
    const group = choice.at === index ? sites : args;
    if (!group.has(index)) group.set(index, n);
  }

  for (const [index, n] of [...sites, ...args]) {
    const { at, file, line, path, via, receiver, element, evidence } = route[index].bindings![n - 1];
    Object.assign(hops[at], { file, line, path });
    Object.assign(hops[index], { evidence, receiver });
    if (at === index) Object.assign(hops[index], { via: via ?? null, element });
  }

  function writeSelection() {
    const ids = [...sites, ...args].sort(([a], [b]) => a - b).map(([i, v]) => i + "." + v);
    if (ids.length) query.set("binding", ids.join(","));
    else query.delete("binding");
  }
  writeSelection();

  function picker(index: number, refresh: () => void) {
    const hop = route[index];
    if (!hop.bindings?.length) return null;
    const entries = hop.bindings;
    const hasBoth = entries.some((b) => b.at === index) && entries.some((b) => b.at !== index);
    return [sites, args].map((group) => {
      const options = entries.map((site, n) => ({ site, n: n + 1 }))
        .filter(({ site }) => (site.at === index) === (group === sites));
      if (!options.length) return null;
      const initial = options[0].site.at;
      const name = hasBoth && group === args ? "Callback argument" : "Call site";
      const select = h(
        "select",
        { "aria-label": name + " for " + label(hop.sym) },
        h("option", { value: 0 }, siteName(route[initial], hop.evidence ?? [])),
        options.map(({ site, n }) =>
          h("option", { value: n }, siteName({ ...route[site.at], ...site }, site.evidence)),
        ),
      );
      select.value = String(group.get(index) ?? 0);
      select.onchange = () => {
        const n = Number(select.value);
        const at = entries[n - 1]?.at ?? initial;
        query.delete("lines");
        if (n) group.set(index, n);
        else group.delete(index);
        writeSelection();
        query.set("step", String(at));
        query.delete("proof");
        refresh();
      };
      const count = options.length + 1 + (hop.more_bindings ? "+" : "");
      return h("label", { class: "binding-picker" }, hops[index].via ? name : count + " call sites", select);
    });
  }
  return { hops, picker, selected: new Map([...sites, ...args]) };
}
