import type { Kind, Sym } from "./api.ts";
import type { Scene } from "./canvas.ts";
import type { Actions, Edge } from "./graph.ts";
import * as api from "./api.ts";
import { CodeView } from "./code.ts";
import { h } from "./dom.ts";
import { Files } from "./files.ts";
import { Graph } from "./graph.ts";
import { Canvas, initial } from "./canvas.ts";
import { tool, icon } from "./icons.ts";
import { access, kindName, label } from "./names.ts";
import { overview } from "./overview.ts";
import { impactView } from "./impact.ts";
import { pathView } from "./path.ts";
import { search } from "./search.ts";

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
  epoch: 0,
};
let fileRequest = 0;
const code = new CodeView(ui.lines, (id) => go(id));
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

function leaveMap() {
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
  ui.map.scrollTop = 0;
  ui.map.scrollLeft = 0;
  if (details) {
    graph.show(n);
    ui.map.prepend(bar);
  } else {
    const scene = scenes.get(s.id) ?? initial(s.id);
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
  if (hashSymbol() == null) ui.panes.classList.remove("wide");
  ui.panes.dataset.show = "map";
  syncTabs();
  const impact = /^#\/impact\/(\d+)\/(\d+)\/([01])$/.exec(location.hash);
  if (impact) {
    const epoch = ++state.epoch;
    state.symbol = null;
    hideSites();
    renderTrail();
    document.title = "Impact · callmap";
    ui.map.replaceChildren(
      impactView(Number(impact[1]), Number(impact[2]), impact[3] === "1", go, (sym) => {
        if (sym.file == null || state.epoch !== epoch) return;
        showSource("code");
        openFile(sym.file, sym.line ?? 0, sym.id).catch(failed);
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
      pathView(Number(path[1]), Number(path[2]), path[3] === "1", go, async (hop) => {
        if (state.epoch !== epoch || hop.file == null) return;
        await openFile(hop.file, hop.line ?? 0, hop.sym.id);
        showSource("code");
      }),
    );
    ui.map.scrollTop = 0;
    if (!state.file) showPane("files");
    return;
  }
  const id = hashSymbol();
  if (id == null) showOverview();
  else showSymbol(id);
}

function saveTrail() {
  try {
    sessionStorage.setItem("callmap.trail", JSON.stringify({ trail: state.trail, at: state.at }));
  } catch {}
}

function loadTrail() {
  try {
    const saved = JSON.parse(sessionStorage.getItem("callmap.trail") ?? "null");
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
    ui.map.replaceChildren(overview(o, go));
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
  if (state.trail.length === 0) {
    ui.trail.append(
      h(
        "span",
        { class: "hint" },
        "Every symbol you open is added here, so you can step back along the way you came.",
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
    list = await api.sites(edge.src, edge.dst, edge.holds, edge.target);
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
          h("span", { class: "text" }, (access(site.roles) ? access(site.roles) + " · " : "") + site.text.trim()),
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

async function start() {
  loadTrail();
  route();
  try {
    const [o, entries] = await Promise.all([api.overview(), api.tree()]);
    state.projectName = o.name ?? "";
    ui.project.textContent = state.projectName;
    if (!state.symbol) document.title = `${state.projectName} - callmap`;
    files.load(entries);
    if (state.file) files.select(state.file.id, state.file.path);
  } catch (e) {
    failed(e);
  }
}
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
  location.hash = state.symbol?.kind === "function" ? "#/path/" + state.symbol.id : "#/path";
};
$("find-path").onclick = () => $("trace").click();
$("find").onclick = () => $("q").focus();
$("browse").onclick = () => showSource("files");
$("clear").onclick = () => {
  state.trail = state.symbol ? [state.symbol] : [];
  state.at = state.trail.length - 1;
  saveTrail();
  renderTrail();
};
document.addEventListener("keydown", (event) => {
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
    localStorage.setItem("callmap.theme", theme === "system" ? "dark" : theme === "dark" ? "light" : "system");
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
  const initial = await api.revision();
  if (initial == null) return;
  $("watch-status").textContent = "Watching files";
  const poll = async () => {
    try {
      const next = await api.revision();
      if (initial !== next) {
        location.reload();
        return;
      }
      $("watch-status").textContent = "Watching files";
    } catch {
      $("watch-status").textContent = "Reconnecting…";
    }
    setTimeout(poll, document.hidden ? 4000 : 500);
  };
  await poll();
}
start();
watch().catch(() => {});
