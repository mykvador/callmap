import * as api from "./api.ts";
import { h } from "./dom.ts";
import { readIds, waypoints } from "./waypoints.ts";
import { search } from "./search.ts";
import { accessFilter } from "./access.ts";
import { access, label } from "./names.ts";

import { tool } from "./icons.ts";
import { playback, type Frame } from "./playback.ts";
import { chooseBindings } from "./bindings.ts";
import { routeTabs, searchButton } from "./routes.ts";
import { stackBindings, stackInput } from "./stack.ts";
import { binding, describe, report, siteCounts, type Traces } from "./traces.ts";
import { download } from "./flow-export.ts";
import { exportPath } from "./export-path.ts";

export function pathView(
  from: number,
  to: number,
  indirect: boolean,
  traces: Traces,
  player: HTMLElement,
  saved: () => void,
  go: (id: number) => void,
  open: (hop: api.Hop, focus?: number, reveal?: boolean) => Promise<void>,
) {
  const result = h("section", { class: "journey", "aria-live": "polite" });
  const run = h("button", { class: "primary" }, "Trace path");
  const possible = h("input", { type: "checkbox", checked: indirect });
  const ids = [from, to];
  const mode = accessFilter();
  const query = new URLSearchParams(location.hash.split("?")[1]);
  const exact = query.get("exact") === "1";
  const frames = exact && query.get("via") ? query.get("via")!.split(",").map(Number) : [];
  const lines = exact && query.has("lines") ? query.get("lines")!.split(",").map(Number) : [];
  const skipped = readIds(query.get("skip"), 64);
  const exclusions = h("div", { class: "exclusions" });
  let version = 0;
  let editing = false;
  const reset = () => {
    editing = true;
    version++;
    player.replaceChildren();
    result.replaceChildren();
    run.disabled = !ids.every(Boolean);
  };
  const stops = waypoints(exact ? new URLSearchParams() : query, reset);
  const fields = ["From", "To"].map((name, i) => {
    const input = h("input", {
      type: "search",
      id: "endpoint-" + i,
      autocomplete: "off",
      spellcheck: "false",
      placeholder: i === 0 ? "Function name" : "Function, field or global",
      role: "combobox",
      "aria-expanded": "false",
      "aria-autocomplete": "list",
      "aria-controls": "matches-" + i,
    });
    const list = h("ul", { id: "matches-" + i, class: "results", hidden: true, role: "listbox" });
    const where = h("small");
    const select = (sym: api.Hit) => {
      input.value = label(sym, true);
      if (i === 1) {
        mode.setTarget(sym.kind);
        swap.disabled = !mode.select.hidden;
      }
      ids[i] = sym.id;
      where.textContent = sym.path ? sym.path + ":" + sym.line : "External";
      where.title = where.textContent;
    };
    input.oninput = () => {
      ids[i] = 0;
      if (i === 1) {
        mode.setTarget();
        swap.disabled = false;
      }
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
      i === 0 ? "function" : "target",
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
  const swap = h(
    "button",
    { class: "swap", title: "Reverse direction", "aria-label": "Reverse direction" },
    "⇄",
  );
  swap.onclick = () => {
    const [a, b] = fields;
    [a.input.value, b.input.value] = [b.input.value, a.input.value];
    [a.where.textContent, b.where.textContent] = [b.where.textContent, a.where.textContent];
    [a.where.title, b.where.title] = [b.where.title, a.where.title];
    ids.reverse();
    stops.reverse();
    reset();
  };
  const title = h("span");
  const action = h("b", null, "Edit");
  const settings = h(
    "button",
    {
      class: "path-toggle",
      "aria-expanded": "false",
      "aria-controls": "path-form",
      "aria-label": "Edit path",
    },
    title,
    action,
  );
  const expand = (show: boolean) => {
    settings.setAttribute("aria-expanded", String(show));
    action.textContent = show ? "Done" : "Edit";
  };
  settings.onclick = () => expand(settings.getAttribute("aria-expanded") !== "true");
  function follow(hash: string) {
    if (hash === location.hash) load();
    else location.hash = hash;
  }
  const stack = stackInput(reset, follow);
  const manual = h(
    "div",
    { class: "manual-path" },
    h("div", { class: "endpoints" }, fields[0].node, swap, fields[1].node),
    stops.tags,
    stops.editor,
    h(
      "div",
      { class: "options" },
      h("label", null, possible, "Include possible pointer calls"),
      mode.select,
      stops.add,
      run,
    ),
    exclusions,
  );
  const heading = h("h1");
  const toggle = h("button", { class: "add-stop", "aria-controls": "stack-input" });
  const form = h(
    "div",
    { id: "path-form" },
    h("div", { class: "eyebrow" }, "Call graph"),
    h("div", { class: "path-heading" }, heading, toggle),
    manual,
    stack.panel,
  );
  function modeStack(enabled: boolean) {
    stack.panel.hidden = !enabled;
    manual.hidden = enabled;
    toggle.setAttribute("aria-expanded", String(enabled));
    toggle.textContent = enabled ? "Find a path" : "Paste stack";
    heading.textContent = enabled ? "Check a stack" : "Find a path";
  }
  modeStack(exact);
  toggle.onclick = () => {
    stack.reset();
    modeStack(!!stack.panel.hidden);
    if (manual.hidden) stack.area.focus();
    else fields[0].input.focus();
  };
  const view = h("div", { class: "finder" }, settings, form, result);
  view.addEventListener("indexchange", (event) => {
    if (editing || !stops.editor.hidden) event.preventDefault();
  });
  possible.onchange = mode.select.onchange = reset;
  const navigate = (ignored: number[]) => {
    if (!stops.ready()) return;
    const params = [];
    if (stops.ids.length) params.push("via=" + stops.ids.join(","));
    if (ignored.length) params.push("skip=" + ignored.join(","));
    if (mode.value !== "any") params.push("access=" + mode.value);
    const suffix = params.length ? "?" + params.join("&") : "";
    const hash = "#/path/" + ids.join("/") + "/" + Number(possible.checked) + suffix;
    follow(hash);
  };
  run.onclick = () => navigate(skipped.filter((id) => !ids.includes(id) && !stops.ids.includes(id)));
  const error = () => {
    player.replaceChildren();
    result.replaceChildren(
      h("p", { class: "warn" }, "Could not load this path. Check the index and choose both endpoints again."),
    );
  };
  async function load() {
    editing = false;
    const stamp = ++version;
    run.disabled = true;
    try {
      if (exact && (frames.length > 126 || frames.some((id) => !Number.isSafeInteger(id) || id <= 0))) {
        throw new Error("Invalid stack");
      }
      if (lines.length && (lines.length !== frames.length + 2 || lines.some((n) => !Number.isSafeInteger(n) || n < 0))) {
        throw new Error("Invalid stack lines");
      }
      if (from && to) result.replaceChildren(h("p", null, "Following calls…"));
      await Promise.all([
        stops.load(),
        ...[from, to].map(async (id, i) => {
          if (!id) return;
          const symbol = await api.brief(id);
          if (stamp === version) fields[i].select(symbol);
        }),
      ]);
      if (stamp !== version) return;
      if (!from || !to) {
        fields[from ? 1 : 0].input.focus();
        return;
      }
      run.disabled = false;
      const requested = Number(query.get("route"));
      let limit = exact || !query.has("route") ? 1 : requested >= 5 ? 10 : 5;
      const searchRoutes = (count: number) =>
        api.routes(from, to, indirect, skipped, mode.value, exact ? frames : stops.ids, exact, count);
      const [response, ignored] = await Promise.all([
        searchRoutes(limit),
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
      let { routes, limited } = response;
      const { mismatch } = response;
      if (exact) {
        if (routes.length) {
          stack.populate(routes[0].map((hop) => hop.sym), lines);
          if (lines.length && !query.has("binding")) {
            const picks = stackBindings(routes[0], lines);
            if (picks) query.set("binding", picks);
          }
        } else {
          const symbols = await Promise.all([from, ...frames, to].map(api.brief));
          if (stamp !== version || !view.isConnected) return;
          stack.populate(symbols, lines);
          const trace = "#/path/" + from + "/" + to + "/1";
          const keepStops = frames.length > 0 && frames.length <= 8 && new Set([from, ...frames, to]).size === frames.length + 2;
          const reason = mismatch
            ? "No matching call at step " + (mismatch.at + 1) + " (" + mismatch.from + " → " + mismatch.to + ")."
            : "This sequence is missing from the index.";
          result.replaceChildren(
            h("p", { class: "warn" }, reason + " Check the order, build target and callback arguments."),
            h("div", { class: "options" },
              keepStops ? h("button", { class: "add-stop", onclick: () => follow(trace + "?via=" + frames.join(",")) }, "Fill gaps between frames") : null,
              h("button", { class: "add-stop", onclick: () => follow(trace) }, "Find a path between endpoints"),
            ),
          );
          expand(true);
          return;
        }
      }
      if (!routes.length) {
        result.replaceChildren(
          h(
            "p",
            null,
            stops.ids.length
              ? "No path through these functions in this order."
              : skipped.length
                ? "No path with these exclusions."
                : indirect
                  ? "No path found in the indexed calls."
                  : "No direct path found. Try including possible pointer calls.",
          ),
        );
        return;
      }
      expand(false);
      title.textContent = fields.map((field) => field.input.value).join(" → ");
      const show = (active: number, expanded?: number) => {
        const choose = (index: number) => {
          query.delete("step");
          query.delete("proof");
          query.delete("binding");
          query.set("route", String(index));
          show(index);
          const current = result.querySelector<HTMLButtonElement>('.route-tabs [aria-pressed="true"]');
          current?.focus({ preventScroll: true });
          current?.scrollIntoView({ block: "nearest", inline: "nearest" });
        };
        const more = async () => {
          const size = limit === 1 ? 5 : 10;
          const next = await searchRoutes(size);
          if (stamp !== version || !tabs.isConnected) return;
          limit = size;
          limited = next.limited;
          if (next.routes.length > routes.length) {
            const firstNew = routes.length;
            routes = next.routes;
            if (size === 10) choose(firstNew);
            else {
              show(active);
              result.querySelector<HTMLButtonElement>('.route-tabs [aria-pressed="true"]')?.focus();
            }
          } else {
            show(active);
          }
        };
        const canExpand = limit === 5 && !limited && routes.length === 5;
        const { hops, picker, selected } = chooseBindings(routes[active], query);
        const visible = routes.map((path, i) => i === active ? hops : path);
        const tabs = routeTabs(visible, active, choose, canExpand ? more : undefined);
        const count = hops.length - 1;
        const unit = mode.select.hidden ? "call" : "step";
        const different = (i: number) => query.has("lines") && i < count && lines[i] > 0 && lines[i] !== hops[i].line;
        const check = hops.some((_, i) => different(i)) ? "Order matches" : "Stack matches";
        const summary = h(
          "h2",
          null,
          count === 0 ? "Same function" : count + " " + unit + (count === 1 ? "" : "s"),
          h("small", null, exact ? check : hops.some((s) => s.via) ? "Possible path" : "Direct path"),
        );
        if (!exact && count > 0 && !limited) {
          if (limit === 1) {
            summary.append(searchButton("Compare paths", more));
          } else if (routes.length === 1) {
            summary.append(h("span", { class: "only-path", role: "status" }, "Only path found"));
          } else if (limit === 10 && routes.length <= 5) {
            tabs.append(h("small", { role: "status" }, "All available paths shown."));
          }
        }
        function updateHash() {
          const hash = location.hash.split("?")[0] + (query.size ? "?" + query : "");
          if (hash !== location.hash) history.replaceState(history.state, "", hash);
        }
        updateHash();
        const trace = () => describe(hops, location.hash);
        const mark = tool("bookmark", "Save path (B)", () => {
          const persisted = traces.toggle(trace());
          sync();
          saved();
          if (!persisted) mark.title = "Storage unavailable. Saved in this tab only.";
        });
        mark.classList.add("save-path");
        const sync = () => {
          const active = traces.has(trace());
          const title = active ? "Remove saved path (B)" : "Save path (B)";
          mark.setAttribute("aria-pressed", String(active));
          mark.setAttribute("aria-label", title);
          mark.title = title;
        };
        sync();
        const name = "callmap-" + [hops[0], hops[count]]
          .map((h) => h.sym.name.replace(/[^\w-]/g, "_")).join("-");
        const saveReport = tool("download", "Download path as Markdown", () => {
          download(new Blob([report(hops)], { type: "text/markdown;charset=utf-8" }), name + ".md");
        });
        const html = tool("code", "Export interactive HTML", () => exportPath(hops, name, summary));
        summary.append(h("span", { class: "path-tools" }, mark, html, saveReport));
        function remember(index: number, proof?: number) {
          if (proof) query.set("proof", String(proof));
          else query.delete("proof");
          if (index > 0) query.set("step", String(index));
          else query.delete("step");
          updateHash();
          traces.visit(trace());
        }
        const steps = h("ol");
        const frames: Frame[] = [];
        const nodes = hops.map((hop, i) => {
          const sym = hop.sym;
          const source = h(
            "button",
            { class: "inspect", title: "Show source" },
            h("b", null, label(sym, true)),
            h("small", null, hop.path ? hop.path + ":" + (hop.line ?? sym.line) : "External"),
          );
          source.disabled = hop.file == null;
          if (!source.disabled)
            frames.push({
              button: source,
              step: i,
              title: label(sym, true),
              open: (reveal) => open(hop, hop.via?.id ?? hops[i + 1]?.sym.id, reveal),
            });
          const step = h(
            "li",
            { class: hop.via ? "uncertain" : "", style: "--delay:" + Math.min(500, i * 65) + "ms" },
            h("span", { class: "step" }, String(i + 1)),
            h(
              "div",
              { class: "hop" },
              source,
              hop.access ? h("span", { class: "certainty" }, access(hop.access) || "calls") : null,
              stops.ids.includes(sym.id)
                ? h("span", { class: "stop-label" }, "Via " + (stops.ids.indexOf(sym.id) + 1))
                : !exact && i > 0 && i < count && skipped.length < 64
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
              h(
                "button",
                {
                  class: "explore",
                  title: "Explore " + sym.name,
                  onclick: () => {
                    if (Number(query.get("step")) !== i) remember(i);
                    go(sym.id);
                  },
                },
                "Map ↗",
              ),
            ),
            different(i)
              ? h("small", { class: "stack-line" }, "Debugger line " + lines[i] + " differs from the selected call site.")
              : null,
            hop.via
              ? h(
                  "details",
                  { class: "via", open: expanded === i || selected.has(i) },
                  h(
                    "summary",
                    null,
                    binding(hop),
                    h(
                      "span",
                      null,
                      hop.bindings?.length ? "Why? · " + siteCounts(hop, i) : "Why?",
                    ),
                  ),
                  picker(i, () => show(active, i)),
                  h(
                    "p",
                    null,
                    hop.receiver
                      ? "Bound to a constant table at this call site."
                      : "The index found this assignment chain. The actual target depends on runtime state.",
                  ),
                  (hop.evidence ?? []).map((e, index) => {
                    const title = label(e.slot, true) + " ← " + label(e.value, true);
                    const button = h(
                      "button",
                      null,
                      h("b", null, title),
                      h("span", null, e.path + ":" + e.line),
                    );
                    frames.push({
                      button,
                      step: i,
                      proof: index + 1,
                      title,
                      open: (reveal) =>
                        open(
                          { sym: e.value, via: null, file: e.file, line: e.line, path: e.path },
                          e.value.id,
                          reveal,
                        ),
                    });
                    return button;
                  }),
                )
              : picker(i, () => show(active, i)),
          );
          steps.append(step);
          return source;
        });
        result.replaceChildren(tabs, summary);
        if (exact) {
          const text = hops.some((hop) => hop.via)
            ? "Function order matches. Dashed steps depend on callback values at runtime."
            : "Function order matches the index. Source lines show indexed calls.";
          result.append(h("p", { class: "stack-note" }, text));
        }
        result.append(steps);
        if (limited)
          result.append(h("p", { class: "warn" }, "Search limit reached. There may be more alternatives."));
        const step = Number(query.get("step"));
        const proof = Number(query.get("proof"));
        let index = frames.findIndex((f) => f.step === step && (f.proof ?? 0) === proof);
        if (index < 0) index = frames.findIndex((f) => f.step === step);
        traces.visit(trace());
        playback(
          player,
          frames,
          index,
          (frame) => {
            remember(frame.step, frame.proof);
            nodes.forEach((node, i) => node.setAttribute("aria-current", String(i === frame.step)));
            for (const item of frames) {
              if (item.proof) item.button.setAttribute("aria-current", String(item === frame));
            }
          },
          error,
        );
      };
      show(Number.isInteger(requested) && requested >= 0 && requested < routes.length ? requested : 0);
    } catch {
      if (stamp === version) error();
    }
  }

  load();
  return view;
}
