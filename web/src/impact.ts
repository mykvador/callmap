import * as api from "./api.ts";
import { accessFilter } from "./access.ts";
import { h } from "./dom.ts";
import { access, label } from "./names.ts";

export function impactView(
  id: number,
  depth: number,
  pointers: boolean,
  go: (id: number) => void,
  open: (sym: api.Sym, focus?: number) => void,
) {
  const mode = accessFilter();
  const title = h("button", { class: "target", onclick: () => go(id) }, "…");
  const pick = h(
    "select",
    { "aria-label": "Caller depth" },
    Array.from({ length: 12 }, (_, i) =>
      h("option", { value: i + 1, selected: depth === i + 1 }, i + 1 + (i ? " levels" : " level")),
    ),
  );
  const indirect = h("input", { type: "checkbox", checked: pointers });
  pick.onchange =
    indirect.onchange =
    mode.select.onchange =
      () => {
        location.hash = "#/impact/" + id + "/" + pick.value + "/" + Number(indirect.checked) + mode.query;
      };
  const filter = h("input", {
    placeholder: "Filter by name or path",
    type: "search",
    "aria-label": "Filter impacted functions",
  });
  const metrics = h("div", { class: "metrics" });
  const rows = h("div", { class: "callers" });
  const detail = h("div", { class: "impact-summary" });
  const status = h("small", { role: "status" }, "Following callers…");
  const container = h(
    "div",
    { class: "impact" },
    h("div", { class: "eyebrow" }, "Impact analysis"),
    h("h1", null, title),
    h(
      "div",
      { class: "options" },
      h("label", null, indirect, "Include possible pointer calls"),
      mode.select,
      pick,
    ),
    metrics,
    detail,
    h("div", { class: "filter-bar" }, filter, status),
    rows,
  );
  let version = 0,
    offset = 0,
    timer = 0;
  const number = (n: number) => n.toLocaleString("en-US");
  const metric = (name: string, count: number) =>
    h("div", null, h("strong", null, number(count)), h("span", null, name));
  async function load(append: boolean) {
    const stamp = ++version;
    if (!append) offset = 0;
    status.textContent = "Following callers…";
    try {
      const data = await api.impact(id, depth, pointers, filter.value, offset, mode.select.value);
      if (stamp !== version || !container.isConnected) return;
      const fn = data.symbol.kind === "function";
      mode.setTarget(data.symbol.kind);
      title.textContent = label(data.symbol, true);
      title.title = "View map";
      metrics.replaceChildren(
        metric(fn ? (pointers ? "One hop" : "Direct callers") : "Users", data.immediate),
        metric("Upstream", data.total - data.immediate),
        metric("Source files", data.files),
        metric("Via pointers", data.possible),
      );
      const max = Math.max(1, ...data.levels);
      const distribution = h("div", {
        class: "distribution",
        "aria-label": "Functions by shortest distance",
      });
      for (const [i, n] of data.levels.entries()) {
        if (!n) break;
        distribution.append(
          h(
            "div",
            null,
            h("span", null, "Level " + (i + 1)),
            h("i", null, h("b", { style: "width:" + (100 * n) / max + "%" })),
            h("span", null, number(n)),
          ),
        );
      }
      detail.replaceChildren(
        distribution,
        h(
          "p",
          null,
          fn
            ? "Functions that can reach this function within the selected depth."
            : "Functions that use this symbol and their callers. Select a user to inspect its access.",
          " Each function counts once, at its nearest level.",
        ),
      );
      if (data.limited)
        detail.append(
          h("p", { class: "warn" }, "Showing the first 50,000 functions. Reduce depth for full results."),
        );
      if (!append) rows.replaceChildren();
      rows.querySelector(".more")?.remove();
      for (const row of data.rows) {
        const s = row.sym;
        const meta =
          row.roles & api.role.CALL
            ? "calls" + (access(row.roles) ? ", " + access(row.roles) : "")
            : access(row.roles);
        const source = h(
          "button",
          {
            class: "inspect",
            title: (row.site ? "Show access · " : "Show definition · ") + (s.path ?? "external"),
            onclick: () => {
              for (const b of rows.querySelectorAll("[aria-current]")) b.removeAttribute("aria-current");
              source.setAttribute("aria-current", "true");
              if (row.site) open({ ...s, file: row.site.file, line: row.site.line }, id);
              else open(s);
            },
          },
          h("b", null, s.name),
          h("small", null, s.path ? s.path + ":" + (row.site?.line ?? s.line) : "External"),
        );
        source.disabled = s.file == null;
        const trace = h(
          "button",
          {
            class: "explore",
            title: "Show path to " + data.symbol.name,
            onclick: () => {
              location.hash = "#/path/" + s.id + "/" + id + "/" + Number(pointers) + mode.query;
            },
          },
          "Path",
        );
        const map = h("button", { class: "explore", onclick: () => go(s.id) }, "Map ↗");
        rows.append(
          h(
            "div",
            { class: "hop" },
            h("span", { class: "level", title: "Level " + row.depth }, String(row.depth)),
            source,
            meta || row.possible ? h("span", { class: "certainty" }, row.possible ? "possible" : meta) : null,
            trace,
            map,
          ),
        );
      }
      offset += data.rows.length;
      status.textContent = number(offset) + " of " + number(data.matches);
      if (!data.matches)
        rows.append(h("p", null, filter.value ? "No matching callers." : "No callers at this depth."));
      if (offset < data.matches)
        rows.append(h("button", { class: "more", onclick: () => load(true) }, "Load more"));
    } catch {
      if (stamp === version) status.textContent = "Could not load the impact report.";
    }
  }
  container.addEventListener("indexchange", (event) => {
    event.preventDefault();
    clearTimeout(timer);
    load(false);
  });
  filter.oninput = () => {
    ++version;
    clearTimeout(timer);
    timer = window.setTimeout(() => load(false), 180);
  };
  load(false);
  return container;
}
