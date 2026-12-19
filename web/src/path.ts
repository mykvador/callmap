import * as api from "./api.ts";
import { h } from "./dom.ts";
import { search } from "./search.ts";
import { label } from "./names.ts";

export function pathView(
  from: number,
  to: number,
  indirect: boolean,
  go: (id: number) => void,
  open: (hop: api.Hop) => Promise<void>,
) {
  const result = h("section", { class: "journey", "aria-live": "polite" });
  const run = h("button", { class: "primary" }, "Trace path");
  const possible = h("input", { type: "checkbox", checked: indirect });
  const ids = [from, to];
  const query = new URLSearchParams(location.hash.split("?")[1]);
  const skipped = [
    ...new Set(
      (query.get("skip") || "")
        .split(",")
        .map(Number)
        .filter((id) => Number.isSafeInteger(id) && id > 0),
    ),
  ].slice(0, 64);
  const exclusions = h("div", { class: "exclusions" });
  let version = 0;
  const reset = () => {
    version++;
    result.replaceChildren();
    run.disabled = !ids.every(Boolean);
  };
  const fields = ["From", "To"].map((name, i) => {
    const input = h("input", {
      type: "search",
      id: "endpoint-" + i,
      autocomplete: "off",
      spellcheck: "false",
      placeholder: "Function name",
      role: "combobox",
      "aria-expanded": "false",
      "aria-autocomplete": "list",
      "aria-controls": "matches-" + i,
    });
    const list = h("ul", { id: "matches-" + i, class: "results", hidden: true, role: "listbox" });
    const where = h("small");
    const select = (sym: api.Hit) => {
      input.value = sym.name;
      ids[i] = sym.id;
      where.textContent = sym.path ? sym.path + ":" + sym.line : "External";
      where.title = where.textContent;
    };
    input.oninput = () => {
      ids[i] = 0;
      where.textContent = "";
      reset();
    };
    search(
      input,
      list,
      (_, hit) => {
        select(hit);
        reset();
        if (run.disabled) fields[1 - i].input.focus();
        else run.focus();
      },
      true,
    );
    return {
      input,
      select,
      where,
      node: h(
        "div",
        { class: "endpoint" },
        h("label", { for: input.id }, name),
        h("div", { class: "search" }, input, list),
        where,
      ),
    };
  });
  const swap = h("button", { class: "swap", title: "Reverse direction", "aria-label": "Reverse direction" }, "⇄");
  swap.onclick = () => {
    const [a, b] = fields;
    [a.input.value, b.input.value] = [b.input.value, a.input.value];
    [a.where.textContent, b.where.textContent] = [b.where.textContent, a.where.textContent];
    [a.where.title, b.where.title] = [b.where.title, a.where.title];
    ids.reverse();
    reset();
  };
  const view = h(
    "div",
    { class: "finder" },
    h("div", { class: "eyebrow" }, "Call graph"),
    h("h1", null, "Find a path"),
    h("div", { class: "endpoints" }, fields[0].node, swap, fields[1].node),
    h("div", { class: "options" }, h("label", null, possible, "Include possible pointer calls"), run),
    exclusions,
    result,
  );
  possible.onchange = reset;
  const navigate = (ignored: number[]) => {
    const hash =
      "#/path/" +
      ids.join("/") +
      "/" +
      Number(possible.checked) +
      (ignored.length ? "?skip=" + ignored.join(",") : "");
    if (hash === location.hash) load();
    else location.hash = hash;
  };
  run.onclick = () => navigate(skipped.filter((id) => !ids.includes(id)));
  const error = () =>
    result.replaceChildren(
      h("p", { class: "warn" }, "Could not load this path. Check the index and choose both functions again."),
    );
  async function load() {
    const stamp = ++version;
    run.disabled = true;
    try {
      if (from && to) result.replaceChildren(h("p", null, "Following calls…"));
      await Promise.all(
        [from, to].map(async (id, i) => {
          if (!id) return;
          const symbol = await api.brief(id);
          if (stamp === version) fields[i].select(symbol);
        }),
      );
      if (stamp !== version) return;
      if (!from || !to) {
        fields[from ? 1 : 0].input.focus();
        return;
      }
      run.disabled = false;
      const [response, ignored] = await Promise.all([
        api.routes(from, to, indirect, skipped),
        Promise.all(skipped.map((id) => api.brief(id).catch(() => null))),
      ]);
      if (stamp !== version || !view.isConnected) return;
      exclusions.replaceChildren(
        ...ignored.map((sym, i) =>
          h(
            "button",
            {
              title: "Allow " + (sym?.path || "function"),
              onclick: () => navigate(skipped.filter((id) => id !== skipped[i])),
            },
            "Skip " + (sym?.name ?? skipped[i]) + " ×",
          ),
        ),
      );
      const { routes, limited } = response;
      if (!routes.length) {
        result.replaceChildren(
          h(
            "p",
            null,
            skipped.length
              ? "No path with these exclusions."
              : indirect
                ? "No path found in the indexed calls."
                : "No direct path found. Try including possible pointer calls.",
          ),
        );
        return;
      }
      const show = (active: number) => {
        const tabs = h("div", { class: "route-tabs", "aria-label": "Alternative paths" });
        if (routes.length > 1)
          routes.forEach((route, index) => {
            tabs.append(
              h(
                "button",
                {
                  "aria-pressed": String(index === active),
                  onclick: () => {
                    query.set("route", String(index));
                    history.replaceState(history.state, "", location.hash.split("?")[0] + "?" + query);
                    show(index);
                  },
                },
                "Path " + (index + 1),
                h("span", null, route.length - 1 + (route.some((x) => x.via) ? " · possible" : " · direct")),
              ),
            );
          });
        const hops = routes[active];
        const count = hops.length - 1;
        const summary = h(
          "h2",
          null,
          count === 0 ? "Same function" : count + (count === 1 ? " call" : " calls"),
          h("small", null, hops.some((s) => s.via) ? "Possible path" : "Direct path"),
        );
        const steps = h("ol");
        const nodes = hops.map((hop, i) => {
          const sym = hop.sym;
          const source = h(
            "button",
            { class: "inspect", title: "Show source" },
            h("b", null, sym.name),
            h("small", null, hop.path ? hop.path + ":" + (hop.line ?? sym.line) : "External"),
          );
          source.onclick = () => {
            for (const b of nodes) b.setAttribute("aria-current", String(source === b));
            open(hop).catch(error);
          };
          source.disabled = hop.file == null;
          const step = h(
            "li",
            { class: hop.via ? "uncertain" : "", style: "--delay:" + Math.min(500, i * 65) + "ms" },
            h("span", { class: "step" }, String(i + 1)),
            h(
              "div",
              { class: "hop" },
              source,
              i > 0 && i < count && skipped.length < 64
                ? h(
                    "button",
                    {
                      class: "skip",
                      title: "Find paths avoiding " + sym.name,
                      onclick: () => navigate([...skipped, sym.id]),
                    },
                    "Skip",
                  )
                : null,
              h("button", { class: "explore", onclick: () => go(sym.id), title: "Explore " + sym.name }, "Map ↗"),
            ),
            hop.via
              ? h(
                  "details",
                  { class: "via" },
                  h(
                    "summary",
                    null,
                    hop.receiver ? hop.receiver.name + "." + hop.via.name : "Possible via " + label(hop.via, true),
                    h("span", null, "Why?"),
                  ),
                  h(
                    "p",
                    null,
                    hop.receiver
                      ? "Bound to a constant table at this call site."
                      : "The index found this assignment chain. The actual target depends on runtime state.",
                  ),
                  (hop.evidence ?? []).map((e) =>
                    h(
                      "button",
                      {
                        onclick: () => {
                          open({ sym: e.value, via: null, file: e.file, line: e.line, path: e.path }).catch(error);
                        },
                      },
                      h("b", null, label(e.slot, true) + " ← " + label(e.value, true)),
                      h("span", null, e.path + ":" + e.line),
                    ),
                  ),
                )
              : null,
          );
          steps.append(step);
          return source;
        });
        result.replaceChildren(tabs, summary, steps);
        if (limited)
          result.append(h("p", { class: "warn" }, "Search limit reached. There may be more alternatives."));
        if (!matchMedia("(max-width: 699px)").matches) nodes[0].click();
      };
      const requested = Number(query.get("route"));
      show(Number.isInteger(requested) && requested >= 0 && requested < routes.length ? requested : 0);
    } catch {
      if (stamp === version) error();
    }
  }

  load();
  return view;
}
