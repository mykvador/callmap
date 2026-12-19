// @ts-check
import * as api from "./api.js";
import { CodeView } from "./code.js";
import { h } from "./dom.js";
import { Files } from "./files.js";
import { Graph } from "./graph.js";
import { Canvas, initial } from "./canvas.js";
import { tool, icon } from "./icons.js";
import { access, kindName, label } from "./names.js";
import { overview } from "./overview.js";
import { impactView } from "./impact.js";
import { pathView } from "./path.js";
import { search } from "./search.js";

/**
 * @typedef {import("./api.js").Sym} Sym
 * @typedef {{ id: number, name: string | null, kind: import("./api.js").Kind, parent?: string }} Step
 *   name is null until the symbol has been loaded once
 */

const $ = (/** @type {string} */ id) => /** @type {HTMLElement} */ (document.getElementById(id));

const ui = {
  project: $("project"),
  trail: $("trail"),
  tabs: $("tabs"),
  panes: $("panes"),
  map: $("map"),
  split: $("split"),
  path: /** @type {HTMLButtonElement} */ ($("path")),
  stale: $("stale"),
  sites: $("sites"),
  lines: $("lines"),
  files: $("files"),
  paneTabs: /** @type {HTMLElement} */ (document.querySelector(".panetabs")),
};

const narrow = matchMedia("(max-width: 699px)");
const stacked = matchMedia("(max-width: 1023px)");

const state = {
  /** @type {Step[]} */
  trail: [],
  at: -1,
  /** @type {Sym | null} */
  symbol: null,
  /** @type {api.FileView | null} */
  file: null,
  projectName: "",
  /** Bumped on every navigation so late answers for an old one are dropped. */
  epoch: 0,
};

let fileRequest = 0;
const code = new CodeView(ui.lines, (id) => go(id));
const files = new Files(ui.files, (entry) => {
  go(entry[1]);
  showSource("code");
});
/** @type {import("./graph.js").Actions} */
const actions = {
  go: (id) => go(id),
  open: (sym) => {
    if (sym.file != null) openFile(sym.file, sym.kind === "file" ? 0 : sym.line ?? 0, sym.id);
    showSource("code");
  },
  sites: (edge, from, to, node) => showSites(edge, from, to, node),
};
const graph = new Graph(ui.map, actions);
/** @type {Canvas | undefined} */
let canvas;
/** @type {Map<number,import("./canvas.js").Scene>} */
const scenes=new Map();
/** @type {boolean|undefined} */
let preferDetails;

function leaveMap() {
  canvas?.close();
  canvas=undefined;
  graph.resize.disconnect();
  ui.map.classList.remove("mapping");
}

/** @param {api.Neighborhood} n @param {boolean} [details] */
function drawSymbol(n,details=preferDetails ?? (n.symbol.kind==="file")) {
  leaveMap();
  const s=n.symbol;
  const bar=h("div",{class:"map-bar"});
  const tabs=h("div",{class:"view-switch"});
  for(const mode of [false,true]) {
    const title=mode ? "Details" : "Graph";
    const button=tool(mode ? "list" : "graph",title,()=>{
      preferDetails=mode;
      hideSites();
      drawSymbol(n,mode);
    },title);
    button.setAttribute("aria-pressed",String(details===mode));
    tabs.append(button);
  }
  bar.append(tabs);
  if(["function","field","global"].includes(s.kind)) {
    const impact=tool("impact","Impact",()=>location.hash="#/impact/"+s.id+"/3/0","Impact");
    impact.classList.add("map-impact");
    bar.append(impact);
  }
  bar.append(h("span",{class:"bar-gap"}));
  ui.map.scrollTop=0;
  ui.map.scrollLeft=0;
  if(details) {
    graph.show(n);
    ui.map.prepend(bar);
  } else {
    const scene=scenes.get(s.id) ?? initial(s.id);
    scenes.delete(s.id);
    scenes.set(s.id,scene);
    if (scenes.size>60) scenes.delete(scenes.keys().next().value ?? -1);
    canvas=new Canvas(n,actions,scene);
    ui.map.classList.add("mapping");
    ui.map.replaceChildren(bar,canvas.panel);
    canvas.restore().catch(failed);
    bar.append(tool("reset","Reset layout",()=>canvas?.reset()),canvas.download);
  }
  const wide=tool("expand","Expand map",()=>{
    ui.panes.classList.toggle("wide");
    syncWide();
  });
  wide.classList.add("wide-toggle");
  bar.append(wide);
  syncWide();
}

function syncWide() {
  const button=ui.map.querySelector(".wide-toggle");
  const wide=ui.panes.classList.contains("wide");
  if(!button)return;
  const title=wide ? "Show source pane" : "Expand map";
  button.setAttribute("title",title);
  button.setAttribute("aria-label",title);
  button.replaceChildren(icon(wide ? "shrink" : "expand"));
}

search(
  /** @type {HTMLInputElement} */ ($("q")),
  /** @type {HTMLUListElement} */ ($("results")),
  (id) => go(id),
);

// Navigation

/** @param {number} id */
function go(id) {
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

/** @param {number} j */
function jump(j) {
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
  if(hashSymbol()==null) ui.panes.classList.remove("wide");
  ui.panes.dataset.show="map";
  syncTabs();
  const impact=/^#\/impact\/(\d+)\/(\d+)\/([01])$/.exec(location.hash);
  if (impact) {
    const epoch=++state.epoch;
    state.symbol=null;
    hideSites();
    renderTrail();
    document.title="Impact · callmap";
    ui.map.replaceChildren(impactView(Number(impact[1]),Number(impact[2]),impact[3]==="1",go,
      (sym)=>{
        if(sym.file==null || state.epoch!==epoch)return;
        showSource("code");
        openFile(sym.file,sym.line??0,sym.id).catch(failed);
      }));
    ui.map.scrollTop=0;
    if(!state.file)showPane("files");
    return;
  }
  const path = /^#\/path(?:\/(\d+)(?:\/(\d+)\/(0|1))?)?$/.exec(location.hash.split("?")[0]);
  if (path) {
    const epoch = ++state.epoch;
    state.symbol = null;
    hideSites();
    renderTrail();
    document.title = "Call path · callmap";
    ui.map.replaceChildren(pathView(Number(path[1]), Number(path[2]), path[3] === "1", go,
      async (hop) => {
        if (state.epoch !== epoch || hop.file == null) return;
        await openFile(hop.file, hop.line ?? 0, hop.sym.id);
        showSource("code");
      }));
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
  } catch {
    // Private windows may refuse storage; the trail then lasts until reload.
  }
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

// Views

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

/** @param {number} id */
async function showSymbol(id) {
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
      await openFile(s.file, s.kind === "file" ? 0 : s.line ?? 0, id);
      if (!narrow.matches) showPane("code");
    } else {
      code.setFocus(id);
    }
  } catch (e) {
    if (epoch === state.epoch) failed(e);
  }
}

/**
 * @param {number} fileId
 * @param {number} line
 * @param {number} focus
 */
async function openFile(fileId, line, focus) {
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

/** @param {unknown} e */
function failed(e) {
  const text =
    e instanceof api.NotFound
      ? "This symbol is not in the index any more. It may have been renamed or removed since the last run."
      : "Lost the connection to callmap. Check that callmap open is still running, then reload.";
  ui.map.replaceChildren(h("p", { class: "error" }, text));
}

function renderTrail() {
  ui.trail.replaceChildren();
  if (state.trail.length === 0) {
    ui.trail.append(h("span", { class: "hint" }, "Every symbol you open is added here, so you can step back along the way you came."));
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

// Where an edge happens

/**
 * @param {import("./graph.js").Edge} edge
 * @param {Sym} from
 * @param {Sym} to
 * @param {HTMLElement} node
 */
async function showSites(edge, from, to, node) {
  graph.light(node);
  const request=++siteRequest;
  const epoch = state.epoch;
  let list;
  try {
    list = await api.sites(edge.src, edge.dst, edge.holds,edge.target);
  } catch (e) {
    failed(e);
    return;
  }
  if (epoch !== state.epoch || request!==siteRequest) return;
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
  /** @param {number} i */
  const open = async (i) => {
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

let siteRequest=0;
function hideSites() {
  siteRequest++;
  ui.sites.hidden = true;
  ui.sites.replaceChildren();
  graph.light(null);
}

// Layout

/** @param {"code" | "files"} pane */
function showPane(pane) {
  ui.lines.hidden = pane !== "code";
  ui.files.hidden = pane !== "files";
  for (const b of ui.paneTabs.querySelectorAll("button")) {
    b.setAttribute("aria-selected", String(b.dataset.pane === pane));
  }
  syncTabs();
}

/** On a phone, switches from the map to the source. @param {"code" | "files"} pane */
function showSource(pane) {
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
  const b = /** @type {HTMLElement} */ (e.target).closest("button");
  if (b?.dataset.pane) showPane(/** @type {"code" | "files"} */ (b.dataset.pane));
});

ui.tabs.addEventListener("click", (e) => {
  const b = /** @type {HTMLElement} */ (e.target).closest("button");
  const view = b?.dataset.show;
  if (!view) return;
  if (view === "map") ui.panes.dataset.show = "map";
  else {
    ui.panes.dataset.show = "code";
    showPane(/** @type {"code" | "files"} */ (view));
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
  /** @param {number} px */
  const set = (px) => {
    const r = ui.panes.getBoundingClientRect();
    const total = stacked.matches ? r.height : r.width;
    const size = Math.round(Math.max(160, Math.min(total - 240, px)));
    ui.panes.style.setProperty(prop(), `${size}px`);
    localStorage.setItem(key(), String(size));
  };
  const current = () => {
    const c = /** @type {HTMLElement} */ (ui.panes.querySelector(".code")).getBoundingClientRect();
    return stacked.matches ? c.height : c.width;
  };

  ui.split.addEventListener("pointerdown", (e) => {
    ui.split.setPointerCapture(e.pointerId);
    const move = (/** @type {PointerEvent} */ m) => {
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

// Start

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
/** @param {boolean} open */
function menuOpen(open) {
  menu.hidden = !open;
  trigger.setAttribute("aria-expanded", String(open));
}
trigger.onclick = () => menuOpen(!!menu.hidden);
document.addEventListener("click", (event) => {
  if (!trigger.contains(/** @type {Node} */ (event.target))) menuOpen(false);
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
  if (event.key === "Escape" && ui.panes.classList.contains("wide")) {ui.panes.classList.remove("wide");syncWide();}
  if (event.key === "Escape" && !menu.hidden) {menuOpen(false); trigger.focus();}
  if (event.key.toLowerCase() === "p" && !event.metaKey && !event.altKey && !event.ctrlKey &&
    !(event.target instanceof HTMLInputElement)) $("trace").click();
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
      if (initial !== next) { location.reload(); return; }
      $("watch-status").textContent = "Watching files";
    } catch { $("watch-status").textContent = "Reconnecting…"; }
    setTimeout(poll, document.hidden ? 4000 : 500);
  };
  await poll();
}

start();
watch().catch(() => {});
