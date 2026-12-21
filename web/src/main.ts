import type { Kind, Sym } from "./api.ts";
import type { Scene } from "./canvas.ts";
import type { Actions, Edge } from "./graph.ts";
import * as api from "./api.ts";
import { CodeView } from "./code.ts";
import { h } from "./dom.ts";
import { Find } from "./find.ts";
import { Files } from "./files.ts";
import { Graph } from "./graph.ts";
import { Canvas, initial } from "./canvas.ts";
import { tool, icon } from "./icons.ts";
import { access, kindName, label } from "./names.ts";
import { overview } from "./overview.ts";
import { impactView } from "./impact.ts";
import { pathView } from "./path.ts";
import { search } from "./search.ts";
import { diagnostics } from "./diagnostics.ts";
import { Traces } from "./traces.ts";
import { Bookmarks } from "./bookmarks.ts";
import { palette, type Choice } from "./palette.ts";

export type Step = {
  id: number;
  name: string | null;
  kind: Kind;
  parent?: string;
};
const $ = (id: string) => document.getElementById(id) as HTMLElement;
const ui = {
  project: $("project"),
  trail: $("trail"),
  tabs: $("tabs"),
  panes: $("panes"),
  map: $("map"),
  split: $("split"),
  path: $("path") as HTMLButtonElement,
  stale: $("stale"),
  playback: $("playback"),
  sites: $("sites"),
  lines: $("lines"),
  files: $("files"),
  paneTabs: document.querySelector(".panetabs") as HTMLElement,
};
const narrow = matchMedia("(max-width: 699px)");
const stacked = matchMedia("(max-width: 1023px)");
const state = {
  trail: [] as Step[],
  at: -1,
  symbol: null as Sym | null,
  file: null as api.FileView | null,
  projectName: "",
  generation: "",
  revision: null as number | null,
  epoch: 0,
};
const choose = palette();
const saved = new Bookmarks();
const traces = new Traces();
let fileRequest = 0;
const code = new CodeView(ui.lines, (id) => go(id));
const find = new Find(code, () => showSource("code"));
ui.path.after(find.button);
ui.stale.before(find.bar);
find.button.disabled = true;
const files = new Files(ui.files, (entry) => {
  go(entry[1]);
  showSource("code");
});
const actions: Actions = {
  go: (id) => go(id),
  open: (sym) => {
    if (sym.file != null) openFile(sym.file, sym.kind === "file" ? 0 : (sym.line ?? 0), sym.id);
    showSource("code");
  },
  sites: (edge, from, to, node) => showSites(edge, from, to, node),
};
const graph = new Graph(ui.map, actions);
let canvas: Canvas | undefined;
const scenes: Map<number, Scene> = new Map();
let preferDetails: boolean | undefined;

function storeScene() {
  if (!canvas) return;
  canvas.state.camera = canvas.viewport.auto ? undefined : { ...canvas.viewport.camera };
  saved.remember(canvas.root, canvas.state);
}
addEventListener("pagehide", storeScene);

function leaveMap() {
  storeScene();
  canvas?.close();
  canvas = undefined;
  graph.resize.disconnect();
  ui.map.classList.remove("mapping");
}

function drawSymbol(n: api.Neighborhood, details: boolean = preferDetails ?? n.symbol.kind === "file") {
  leaveMap();
  const s = n.symbol;
  const bar = h("div", { class: "map-bar" });
  const tabs = h("div", { class: "view-switch" });
  for (const mode of [false, true]) {
    const title = mode ? "Details" : "Graph";
    const button = tool(
      mode ? "list" : "graph",
      title,
      () => {
        preferDetails = mode;
        hideSites();
        drawSymbol(n, mode);
      },
      title,
    );
    button.setAttribute("aria-pressed", String(details === mode));
    tabs.append(button);
  }
  bar.append(tabs);
  if (["function", "field", "global"].includes(s.kind)) {
    const impact = tool("impact", "Impact", () => (location.hash = "#/impact/" + s.id + "/3/0"), "Impact");
    impact.classList.add("map-impact");
    bar.append(impact);
  }
  bar.append(h("span", { class: "bar-gap" }));
  const mark = tool("bookmark", "Save symbol (B)", () => toggleBookmark());
  mark.classList.add("save-symbol");
  bar.append(mark);
  ui.map.scrollTop = 0;
  ui.map.scrollLeft = 0;
  if (details) {
    graph.show(n);
    ui.map.prepend(bar);
  } else {
    const scene = scenes.get(s.id) ?? saved.recall(s) ?? initial(s.id);
    scenes.delete(s.id);
    scenes.set(s.id, scene);
    if (scenes.size > 60) scenes.delete(scenes.keys().next().value ?? -1);
    canvas = new Canvas(n, actions, scene);
    ui.map.classList.add("mapping");
    ui.map.replaceChildren(bar, canvas.panel);
    canvas.restore().catch(failed);
    bar.append(
      tool("reset", "Reset layout", () => canvas?.reset()),
      canvas.download,
    );
  }
  const wide = tool("expand", "Expand map", () => {
    ui.panes.classList.toggle("wide");
    syncWide();
  });
  wide.classList.add("wide-toggle");
  bar.append(wide);
  syncWide();
  syncBookmarks();
}

function syncWide() {
  const button = ui.map.querySelector(".wide-toggle");
  const wide = ui.panes.classList.contains("wide");
  if (!button) return;
  const title = wide ? "Show source pane" : "Expand map";
  button.setAttribute("title", title);
  button.setAttribute("aria-label", title);
  button.replaceChildren(icon(wide ? "shrink" : "expand"));
}
search($("q") as HTMLInputElement, $("results") as HTMLUListElement, (id) => go(id));

function go(id: number) {
  if (!state.symbol && state.trail[state.at]?.id === id) {
    jump(state.at);
    return;
  }
  if (state.symbol?.id === id) {
    if (state.symbol.file != null) openFile(state.symbol.file, state.symbol.line ?? 0, id);
    return;
  }
  state.trail = state.trail.slice(0, state.at + 1);
  state.trail.push({ id, name: null, kind: "function" });
  if (state.trail.length > 60) state.trail.shift();
  state.at = state.trail.length - 1;
  history.pushState({ at: state.at }, "", `#/s/${id}`);
  saveTrail();
  route();
}

function jump(j: number) {
  if (j === state.at && state.symbol) return;
  state.at = j;
  history.pushState({ at: j }, "", `#/s/${state.trail[j].id}`);
  saveTrail();
  route();
}
addEventListener("popstate", (e) => {
  const id = hashSymbol();
  const at = e.state?.at;
  if (id != null && typeof at === "number" && state.trail[at]?.id === id) {
    state.at = at;
  } else if (id != null) {
    const known = state.trail.findIndex((s) => s.id === id);
    if (known >= 0) state.at = known;
    else {
      state.trail = state.trail.slice(0, state.at + 1);
      state.trail.push({ id, name: null, kind: "function" });
      state.at = state.trail.length - 1;
    }
  }

  saveTrail();
  route();
});

function hashSymbol() {
  const m = /^#\/s\/(\d+)$/.exec(location.hash);
  return m ? Number(m[1]) : null;
}

function route() {
  leaveMap();
  ui.playback.replaceChildren();
  if (hashSymbol() == null) ui.panes.classList.remove("wide");
  ui.panes.dataset.show = "map";
  syncTabs();
  if (location.hash === "#/diagnostics") {
    const epoch = ++state.epoch;
    state.symbol = null;
    hideSites();
    renderTrail();
    document.title = "Diagnostics · callmap";
    ui.map.replaceChildren(
      diagnostics((file, line) => {
        if (epoch !== state.epoch) return;
        showSource("code");
        openFile(file, line, -1).catch(failed);
      }),
    );
    ui.map.scrollTop = 0;
    if (!state.file) showPane("files");
    return;
  }
  const impact = /^#\/impact\/(\d+)\/(\d+)\/([01])$/.exec(location.hash.split("?")[0]);
  if (impact) {
    const epoch = ++state.epoch;
    state.symbol = null;
    hideSites();
    renderTrail();
    document.title = "Impact · callmap";
    ui.map.replaceChildren(
      impactView(Number(impact[1]), Number(impact[2]), impact[3] === "1", go, (sym, focus) => {
        if (sym.file == null || state.epoch !== epoch) return;
        showSource("code");
        openFile(sym.file, sym.line ?? 0, focus ?? sym.id).catch(failed);
      }),
    );
    ui.map.scrollTop = 0;
    if (!state.file) showPane("files");
    return;
  }
  const path = /^#\/path(?:\/(\d+)(?:\/(\d+)\/(0|1))?)?$/.exec(location.hash.split("?")[0]);
  if (path) {
    const epoch = ++state.epoch;
    state.symbol = null;
    hideSites();
    renderTrail();
    document.title = "Call path · callmap";
    ui.map.replaceChildren(
      pathView(
        Number(path[1]),
        Number(path[2]),
        path[3] === "1",
        traces,
        ui.playback,
        syncBookmarks,
        go,
        async (hop, focus, reveal) => {
          if (state.epoch !== epoch || hop.file == null) return;
          await openFile(hop.file, hop.line ?? 0, focus ?? hop.sym.id);
          if (state.epoch !== epoch) return;
          if (reveal) showSource("code");
          else showPane("code");
        },
      ),
    );
    ui.map.scrollTop = 0;
    if (!state.file) showPane("files");
    return;
  }
  const id = hashSymbol();
  if (id == null) showOverview();
  else showSymbol(id);
}

function trailKey() {
  return "callmap.trail." + state.generation;
}

function saveTrail() {
  try {
    sessionStorage.setItem(trailKey(), JSON.stringify({ trail: state.trail, at: state.at }));
  } catch {}
}

function loadTrail() {
  try {
    const saved = JSON.parse(sessionStorage.getItem(trailKey()) ?? "null");
    if (saved && Array.isArray(saved.trail)) {
      state.trail = saved.trail;
      state.at = Math.min(saved.at, saved.trail.length - 1);
    }
  } catch {
    state.trail = [];
  }
  const id = hashSymbol();
  if (id != null && state.trail[state.at]?.id !== id) {
    state.trail.push({ id, name: null, kind: "function" });
    state.at = state.trail.length - 1;
  }
  history.replaceState({ at: state.at }, "");
}

async function showOverview() {
  const epoch = ++state.epoch;
  state.symbol = null;
  renderTrail();
  hideSites();
  document.title = state.projectName ? `${state.projectName} - callmap` : "callmap";
  try {
    const o = await api.overview();
    if (epoch !== state.epoch) return;
    ui.map.replaceChildren(
      overview(o, go, (hop, focus) => {
        if (epoch !== state.epoch || !hop.file) return;
        openFile(hop.file, hop.line ?? 0, focus)
          .then(() => {
            if (epoch === state.epoch) showSource("code");
          })
          .catch(failed);
      }),
    );
    ui.map.scrollTop = 0;
  } catch (e) {
    failed(e);
  }
  if (!state.file) showPane("files");
}

async function showSymbol(id: number) {
  const epoch = ++state.epoch;
  try {
    const n = await api.symbol(id);
    if (epoch !== state.epoch) return;
    const s = n.symbol;
    state.symbol = s;
    const step = state.trail[state.at];
    if (step && step.id === id) Object.assign(step, { name: s.name, kind: s.kind, parent: s.parent });
    saveTrail();
    renderTrail();
    hideSites();
    drawSymbol(n);
    document.title = `${label(s, true)} - ${state.projectName || "callmap"}`;
    if (s.file != null) {
      await openFile(s.file, s.kind === "file" ? 0 : (s.line ?? 0), id);
      if (!narrow.matches) showPane("code");
    } else {
      code.setFocus(id);
    }
  } catch (e) {
    if (epoch === state.epoch) failed(e);
  }
}

async function openFile(fileId: number, line: number, focus: number) {
  const epoch = state.epoch;
  const request = ++fileRequest;
  const f = await api.file(fileId);
  if (epoch !== state.epoch || request !== fileRequest) return;
  state.file = f;
  code.show(f, line, focus);
  find.button.disabled = false;
  find.refresh();
  const slash = f.path.lastIndexOf("/");
  ui.path.replaceChildren(f.path.slice(0, slash + 1), h("b", null, f.path.slice(slash + 1)));
  ui.path.title = `${f.path} (show in the file list)`;
  ui.stale.hidden = !f.stale;
  files.select(f.id, f.path);
}

function failed(e: unknown) {
  const text =
    e instanceof api.NotFound
      ? "This symbol is not in the index any more. It may have been renamed or removed since the last run."
      : "Lost the connection to callmap. Check that callmap open is still running, then reload.";
  ui.map.replaceChildren(h("p", { class: "error" }, text));
}

function renderTrail() {
  ui.trail.replaceChildren();
  const back = tool("back", "Previous symbol", () => jump(state.at - (state.symbol ? 1 : 0)));
  const forward = tool("arrow", "Next symbol", () => jump(state.at + 1));
  const home = tool("grid", "Overview", () => (location.hash = "#/"));
  back.disabled = state.at < (state.symbol ? 1 : 0);
  forward.disabled = state.at >= state.trail.length - 1;
  const history = $("history");
  history.replaceChildren(back, forward, home);
  if (traces.last && !location.hash.startsWith("#/path")) {
    const { hash, name } = traces.last;
    const resume = tool("path", "Return to " + name, () => (location.hash = hash));
    resume.classList.add("resume-path");
    resume.append(h("span", null, "Resume path"));
    history.append(resume);
  }
  if (state.trail.length === 0) {
    ui.trail.append(
      h(
        "span",
        { class: "hint" },
        location.hash.startsWith("#/path")
          ? "Call path"
          : location.hash.startsWith("#/impact")
            ? "Change impact"
            : location.hash === "#/diagnostics"
              ? "Diagnostics"
              : "Project overview",
      ),
    );
    return;
  }
  state.trail.forEach((step, j) => {
    if (j > 0) ui.trail.append(h("span", { class: "sep", "aria-hidden": "true" }, "›"));
    ui.trail.append(
      h(
        "button",
        {
          class: `k-${step.kind}`,
          "aria-current": j === state.at && state.symbol ? "true" : null,
          title: step.name === null ? null : kindName(step.kind),
          onclick: () => jump(j),
        },
        step.name === null ? "…" : label({ name: step.name, kind: step.kind, parent: step.parent }, true),
      ),
    );
  });
  const current = ui.trail.querySelector('[aria-current="true"]');
  current?.scrollIntoView({ block: "nearest", inline: "nearest" });
}

async function showSites(edge: Edge, from: Sym, to: Sym, node: HTMLElement) {
  graph.light(node);
  const request = ++siteRequest;
  const epoch = state.epoch;
  let list;
  try {
    list = await api.sites(edge.src, edge.dst, edge.holds, edge.target, edge.mask);
  } catch (e) {
    failed(e);
    return;
  }
  if (epoch !== state.epoch || request !== siteRequest) return;
  showSource("code");
  const close = h("button", { onclick: () => hideSites() }, "Close");
  const what = edge.holds
    ? [h("b", null, label(to, true)), " stored in ", h("b", null, label(from, true))]
    : [h("b", null, label(from, true)), " to ", h("b", null, label(to, true))];
  const count = list.length === 1 ? "1 place" : `${list.length} places`;
  const header = h("header", null, h("p", null, what, `, ${count}`), close);
  if (list.length === 0) {
    const why = edge.holds
      ? "No assignment writes it there directly. It arrives through another pointer or parameter."
      : "The index has no locations for this.";
    ui.sites.replaceChildren(header, h("p", { class: "placeholder" }, why));
    ui.sites.hidden = false;
    return;
  }
  const ol = h("ol");
  const open = async (i: number) => {
    const site = list[i];
    for (const [j, b] of [...ol.querySelectorAll("button")].entries()) {
      b.setAttribute("aria-current", String(j === i));
    }
    await openFile(site.file, site.line, state.symbol?.id ?? -1);
  };
  list.forEach((site, i) => {
    ol.append(
      h(
        "li",
        null,
        h(
          "button",
          {
            onclick: () => {
              open(i);
              showSource("code");
            },
          },
          h("span", { class: "loc" }, `${site.path}:${site.line}`),
          h(
            "span",
            { class: "text" },
            (access(site.roles) ? access(site.roles) + " · " : "") + site.text.trim(),
          ),
        ),
      ),
    );
  });
  ui.sites.replaceChildren(header, ol);
  ui.sites.hidden = false;
  showPane("code");
  open(0);
}
let siteRequest = 0;

function hideSites() {
  siteRequest++;
  ui.sites.hidden = true;
  ui.sites.replaceChildren();
  graph.light(null);
}

function showPane(pane: "code" | "files") {
  ui.lines.hidden = pane !== "code";
  find.button.hidden = pane !== "code";
  if (pane !== "code" && !find.bar.hidden) find.close();
  ui.files.hidden = pane !== "files";
  for (const b of ui.paneTabs.querySelectorAll("button")) {
    b.setAttribute("aria-selected", String(b.dataset.pane === pane));
  }

  syncTabs();
}

function showSource(pane: "code" | "files") {
  ui.panes.classList.remove("wide");
  syncWide();
  showPane(pane);
  if (narrow.matches) {
    ui.panes.dataset.show = "code";
    syncTabs();
  }
}

function syncTabs() {
  const view = ui.panes.dataset.show === "map" ? "map" : ui.files.hidden ? "code" : "files";
  for (const b of ui.tabs.querySelectorAll("button")) {
    b.setAttribute("aria-selected", String(b.dataset.show === view));
  }
}
ui.paneTabs.addEventListener("click", (e) => {
  const b = (e.target as HTMLElement).closest("button");
  if (b?.dataset.pane) showPane(b.dataset.pane as "code" | "files");
});
ui.tabs.addEventListener("click", (e) => {
  const b = (e.target as HTMLElement).closest("button");
  const view = b?.dataset.show;
  if (!view) return;
  if (view === "map") ui.panes.dataset.show = "map";
  else {
    ui.panes.dataset.show = "code";
    showPane(view as "code" | "files");
  }

  syncTabs();
});
ui.path.addEventListener("click", () => showSource("files"));
splitter();

function splitter() {
  const key = () => (stacked.matches ? "callmap.codeHeight" : "callmap.codeWidth");
  const prop = () => (stacked.matches ? "--code-height" : "--code-width");
  const apply = () => {
    const saved = localStorage.getItem(key());
    ui.panes.style.removeProperty("--code-width");
    ui.panes.style.removeProperty("--code-height");
    if (saved) ui.panes.style.setProperty(prop(), `${saved}px`);
  };
  const set = (px: number) => {
    const r = ui.panes.getBoundingClientRect();
    const total = stacked.matches ? r.height : r.width;
    const size = Math.round(Math.max(160, Math.min(total - 240, px)));
    ui.panes.style.setProperty(prop(), `${size}px`);
    localStorage.setItem(key(), String(size));
  };
  const current = () => {
    const c = (ui.panes.querySelector(".code") as HTMLElement).getBoundingClientRect();
    return stacked.matches ? c.height : c.width;
  };
  ui.split.addEventListener("pointerdown", (e) => {
    ui.split.setPointerCapture(e.pointerId);
    const move = (m: PointerEvent) => {
      const r = ui.panes.getBoundingClientRect();
      set(stacked.matches ? r.bottom - m.clientY : r.right - m.clientX);
    };
    const up = () => {
      ui.split.removeEventListener("pointermove", move);
      ui.split.removeEventListener("pointerup", up);
    };
    ui.split.addEventListener("pointermove", move);
    ui.split.addEventListener("pointerup", up);
  });
  ui.split.addEventListener("keydown", (e) => {
    const grow = stacked.matches ? "ArrowUp" : "ArrowLeft";
    const shrink = stacked.matches ? "ArrowDown" : "ArrowRight";
    if (e.key === grow) set(current() + 24);
    else if (e.key === shrink) set(current() - 24);
    else return;
    e.preventDefault();
  });
  stacked.addEventListener("change", apply);
  narrow.addEventListener("change", () => {
    ui.panes.dataset.show = "map";
    syncTabs();
  });
  apply();
}

function syncBookmarks() {
  const mark = ui.map.querySelector(".save-symbol");
  const active = state.symbol && saved.has(state.symbol.id);
  mark?.setAttribute("aria-pressed", String(!!active));
  const text = active ? "Remove bookmark (B)" : "Save symbol (B)";
  mark?.setAttribute("title", text);
  mark?.setAttribute("aria-label", text);
  const n = saved.list().length + traces.list().length;
  $("saved").replaceChildren(icon("bookmark", 15), h("span", null, "Saved"), n ? h("b", null, n) : "");
}

function toggleBookmark() {
  if (!state.symbol) {
    ui.map.querySelector<HTMLButtonElement>(".save-path")?.click();
    return;
  }
  const stored = saved.toggle(state.symbol);
  storeScene();
  syncBookmarks();
  canvas?.notify(
    stored
      ? saved.has(state.symbol.id)
        ? "Map saved"
        : "Bookmark removed"
      : "Storage unavailable. Saved in this tab only.",
  );
}

function bookmarks() {
  choose(
    "Saved maps and paths",
    [
      ...traces.list().map(
        (trace): Choice => ({
          name: trace.name,
          detail: trace.detail,
          glyph: "path",
          run: () => (location.hash = trace.hash),
        }),
      ),
      ...saved.list().map(
        (s): Choice => ({
          name: label(s, true),
          detail: s.path,
          glyph: "bookmark",
          run: () => go(s.id),
        }),
      ),
    ],
    "Press B to save a map or a path.",
  );
}

function quickActions() {
  const opts: Choice[] = [
    { name: "Search symbols", key: "/", glyph: "search", run: () => $("q").focus() },
    { name: "Find a call path", key: "P", glyph: "path", run: () => $("trace").click() },
    { name: "Saved maps and paths", glyph: "bookmark", run: bookmarks },
    { name: "Browse files", glyph: "folder", run: () => $("browse").click() },
    { name: "Project overview", glyph: "grid", run: () => (location.hash = "#/") },
    { name: "Compiler diagnostics", glyph: "warning", run: () => (location.hash = "#/diagnostics") },
    { name: $("theme").textContent ?? "Change theme", glyph: "sun", run: () => $("theme").click() },
    { name: $("motion").textContent ?? "Animations", glyph: "layers", run: () => $("motion").click() },
    { name: "Clear trail", glyph: "reset", run: () => $("clear").click() },
  ];
  const s = state.symbol;
  if (s) {
    opts.unshift({
      name: saved.has(s.id) ? "Remove bookmark" : "Save symbol and map",
      glyph: "bookmark",
      key: "B",
      run: toggleBookmark,
    });
    if (["function", "field", "global"].includes(s.kind))
      opts.unshift({
        name: "Inspect impact",
        glyph: "impact",
        detail: s.name,
        run: () => (location.hash = "#/impact/" + s.id + "/3/0"),
      });
    if (canvas)
      opts.push({ name: "Fit map to view", key: "F", glyph: "fit", run: () => canvas?.viewport.fit() });
  }
  for (const step of state.trail.slice(-12).reverse()) {
    if (step.name)
      opts.push({
        name: step.name,
        detail: "Recent · " + kindName(step.kind),
        glyph: "history",
        run: () => go(step.id),
      });
  }
  choose("Quick actions", opts);
}

function applyStatus(project: api.Status) {
  state.projectName = project.name;
  ui.project.textContent = project.target ? project.name + " · " + project.target : project.name;
  ui.project.title = project.target ? "CMake target · " + project.target : project.name;
  if (state.generation !== project.generation) {
    state.generation = project.generation;
    saved.load(project.generation);
    traces.load(project.generation);
    scenes.clear();
    state.trail = [];
    state.at = -1;
    loadTrail();
    syncBookmarks();
  }
  state.revision = project.revision;
  const health = $("health");
  health.hidden = false;
  health.classList.toggle("broken", !!project.broken);
  const title = project.broken ? project.broken + " with errors" : project.units + " units";
  health.replaceChildren(icon(project.broken ? "warning" : "check", 15), h("span", null, title));
  health.title = "Compiler diagnostics · " + title;
  health.setAttribute("aria-label", health.title);
  $("watch-status").textContent = project.revision == null ? "Local index" : "Watching files";
}

async function start() {
  try {
    applyStatus(await api.status());
    route();
    if (state.revision != null) watch();
    await loadFiles();
  } catch (e) {
    failed(e);
  }
}

async function loadFiles() {
  files.load(await api.tree());
  if (state.file) files.select(state.file.id, state.file.path);
}

$("commands").append(icon("command", 18));
$("commands").onclick = quickActions;
$("health").onclick = $("diagnose").onclick = () => (location.hash = "#/diagnostics");
$("saved").onclick = bookmarks;
document.querySelector(".top .search")?.prepend(icon("search", 16));

const menu = $("menu");
const trigger = $("menu-toggle");

function menuOpen(open: boolean) {
  menu.hidden = !open;
  trigger.setAttribute("aria-expanded", String(open));
}
trigger.onclick = () => menuOpen(!!menu.hidden);
document.addEventListener("click", (event) => {
  if (!trigger.contains(event.target as Node)) menuOpen(false);
});
$("trace").onclick = () => {
  ui.panes.dataset.show = "map";
  syncTabs();
  const s = state.symbol;
  if (s?.kind === "function") location.hash = "#/path/" + s.id;
  else if (s?.kind === "field" || s?.kind === "global") location.hash = "#/path/0/" + s.id + "/0";
  else location.hash = "#/path";
};
$("find-path").onclick = () => $("trace").click();
$("find").onclick = () => $("q").focus();
$("browse").onclick = () => {
  showSource("files");
  files.focus();
};
$("clear").onclick = () => {
  traces.visit();
  state.trail = state.symbol ? [state.symbol] : [];
  state.at = state.trail.length - 1;
  saveTrail();
  renderTrail();
};
document.addEventListener("keydown", (event) => {
  if (document.querySelector(".export-path[open]")) return;
  if (event.key.toLowerCase() === "k" && (event.ctrlKey || event.metaKey)) {
    event.preventDefault();
    quickActions();
    return;
  }
  if (document.querySelector("dialog[open]")) return;
  if (state.file && (event.ctrlKey || event.metaKey) && ["f", "g"].includes(event.key.toLowerCase())) {
    event.preventDefault();
    find.open(event.key.toLowerCase() === "g");
    return;
  }
  if (
    event.key.toLowerCase() === "b" &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.metaKey &&
    !(event.target instanceof HTMLInputElement)
  ) {
    toggleBookmark();
  }
  if (
    !event.ctrlKey &&
    !event.altKey &&
    !event.metaKey &&
    menu.hidden &&
    !(event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement) &&
    (event.key === "j" || event.key === "k")
  ) {
    const button = ui.playback.querySelector<HTMLButtonElement>(
      event.key === "j" ? ".frame-next" : ".frame-prev",
    );
    if (button && !button.disabled) {
      event.preventDefault();
      button.click();
    }
  }
  if (event.key === "Escape" && ui.panes.classList.contains("wide")) {
    ui.panes.classList.remove("wide");
    syncWide();
  }
  if (event.key === "Escape" && !menu.hidden) {
    menuOpen(false);
    trigger.focus();
  }
  if (
    event.key.toLowerCase() === "p" &&
    !event.metaKey &&
    !event.altKey &&
    !event.ctrlKey &&
    !(event.target instanceof HTMLInputElement)
  )
    $("trace").click();
});

function preferences() {
  const root = document.documentElement;
  const theme = localStorage.getItem("callmap.theme") ?? "system";
  root.dataset.theme = theme;
  $("theme").textContent = "Theme · " + theme;
  $("theme").onclick = () => {
    localStorage.setItem(
      "callmap.theme",
      theme === "system" ? "dark" : theme === "dark" ? "light" : "system",
    );
    preferences();
  };
  const motion = localStorage.getItem("callmap.motion") !== "off";
  root.classList.toggle("still", !motion);
  $("motion").textContent = "Animations · " + (motion ? "on" : "off");
  $("motion").onclick = () => {
    localStorage.setItem("callmap.motion", motion ? "off" : "on");
    preferences();
  };
}
preferences();

async function watch() {
  if (state.revision == null) return;
  let delay = 150;
  try {
    const current = await api.revision(state.revision);
    if (current !== state.revision) {
      const project = await api.status();
      api.invalidate();
      storeScene();
      const sameProject = project.generation === state.generation;
      const sourceTab = narrow.matches && ui.panes.dataset.show === "code";
      const previous = sameProject ? state.file : null;
      applyStatus(project);
      state.file = null;
      code.clear();
      find.button.disabled = true;
      ui.path.replaceChildren();
      ui.stale.hidden = true;
      const view = ui.map.firstElementChild;
      const reload = !sameProject || !view || view.dispatchEvent(new Event("indexchange", { cancelable: true }));
      if (reload) route();
      if (sourceTab && sameProject) {
        ui.panes.dataset.show = "code";
        syncTabs();
      }
      const active = document.activeElement;
      if (active?.matches('input[role="combobox"][aria-expanded="true"]')) {
        active.dispatchEvent(new Event("indexchange"));
      }
      if (previous && (!reload || (!hashSymbol() && !location.hash.startsWith("#/path")))) {
        openFile(previous.id, code.mark, -1).catch(() => showPane("files"));
      }
      await loadFiles();
    }
    $("watch-status").textContent = "Watching files";
  } catch {
    $("watch-status").textContent = "Reconnecting…";
    delay = 1000;
  }
  setTimeout(watch, document.hidden ? 4000 : delay);
}
start();
