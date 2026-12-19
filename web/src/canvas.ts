import type { Expansion, Link, Point, Relation, Vertex } from "./flow-model.ts";
import type { Actions } from "./graph.ts";
import type { Camera } from "./viewport.ts";
import * as api from "./api.ts";
import { h, svg } from "./dom.ts";
import { tool } from "./icons.ts";
import { label } from "./names.ts";
import { batch, layout } from "./flow-model.ts";
import { card, wire, arrows, positionWires, relation } from "./flow-render.ts";
import { exportMap } from "./flow-export.ts";
import { Viewport } from "./viewport.ts";

export type Scene = {
  expanded: Expansion;
  moved: Map<number, Point>;
  visible: Set<Relation>;
  camera?: Camera;
};

export function initial(id: number): Scene {
  return {
    expanded: new Map([[id, [batch, batch]]]),
    moved: new Map(),
    visible: new Set(["call", "via", "data"]),
  };
}

export class Canvas {
  root: api.Sym;
  actions: Actions;
  state: Scene;
  known: Map<number, api.Neighborhood>;
  paths: Map<string, SVGElement>;
  cards: Map<number, SVGElement>;
  panel: HTMLDivElement;
  world: SVGElement;
  scene: SVGElement;
  viewport: Viewport;
  status: HTMLSpanElement;
  note: HTMLSpanElement;
  popup: HTMLDivElement;
  legend: HTMLDivElement;
  controller: AbortController;
  portrait: MediaQueryList;
  model: {
    nodes: Map<number, Vertex>;
    links: Map<string, Link>;
  };
  download: HTMLButtonElement;
  dismiss: number | undefined;

  constructor(data: api.Neighborhood, actions: Actions, state: Scene) {
    this.root = data.symbol;
    this.actions = actions;
    this.state = state;
    this.known = new Map([[this.root.id, data]]);
    this.paths = new Map();
    this.cards = new Map();
    this.panel = h("div", { class: "flow" });
    this.world = svg("g", { class: "world" });
    this.scene = svg("svg", {
      class: "scene",
      tabindex: 0,
      role: "group",
      "aria-label": "Call map. Drag to pan, scroll to zoom. Use plus buttons to expand.",
    });
    this.scene.append(arrows(), this.world);
    this.panel.append(this.scene);
    this.viewport = new Viewport(this.panel, this.scene, this.world, (id, x, y) => this.move(id, x, y));
    this.status = h("span", { class: "map-counts" });
    this.note = h("span", { class: "map-note", role: "status", hidden: true });
    this.popup = h("div", { class: "graph-popup", hidden: true });
    this.legend = h("div", { class: "legend", "aria-label": "Filter links" });
    this.panel.append(this.legend, this.status, this.note, this.popup);
    this.controller = new AbortController();
    this.portrait = matchMedia("(max-width: 599px)");
    this.portrait.addEventListener(
      "change",
      () => {
        this.state.moved.clear();
        this.viewport.auto = true;
        this.render();
      },
      { signal: this.controller.signal },
    );
    this.model = this.compute();
    this.render();
    this.scene.addEventListener("click", (e) => this.pick(e));
    this.scene.addEventListener("contextmenu", (e) => {
      if (!(e.target instanceof Element)) return;
      const v = e.target.closest(".vertex");
      if (v) {
        e.preventDefault();
        this.menu(v, e);
      }
    });
    this.scene.addEventListener("keydown", (e) => {
      if (e.key !== "Enter" && e.key !== " ") return;
      e.preventDefault();
      this.pick(e);
    });
    this.scene.addEventListener("pointerover", (e) => {
      if (!this.viewport.points.size) this.highlight(e.target);
    });
    this.scene.addEventListener("pointerleave", () => this.highlight(null));
    this.scene.addEventListener("focusin", (e) => this.highlight(e.target));
    this.scene.addEventListener("focusout", () => this.highlight(null));
    const opts = { signal: this.controller.signal };
    document.addEventListener(
      "keydown",
      (e) => {
        if (e.key === "Escape") this.popup.hidden = true;
        if (
          e.key.toLowerCase() === "f" &&
          !e.ctrlKey &&
          !e.metaKey &&
          !e.altKey &&
          !(e.target instanceof HTMLInputElement)
        )
          this.viewport.fit();
      },
      opts,
    );
    document.addEventListener(
      "pointerdown",
      (e) => {
        if (!this.popup.contains(e.target as Node)) this.popup.hidden = true;
      },
      opts,
    );
    this.download = tool("download", "Export map", () => {
      this.showPopup(
        this.download.getBoundingClientRect().left,
        this.download.getBoundingClientRect().bottom + 6,
        [
          ...["svg", "png", "dot"].map((ext) =>
            tool(
              "download",
              "Download " + ext.toUpperCase(),
              () => {
                exportMap(this.scene, this.model, this.root.name, ext).catch(() =>
                  this.notify("Export failed. Try SVG."),
                );
              },
              ext === "dot" ? "Graphviz (.dot)" : ext.toUpperCase() + " image",
            ),
          ),
        ],
      );
    });
  }

  async restore() {
    if (this.state.camera) {
      this.viewport.auto = false;
      this.viewport.camera = { ...this.state.camera };
    }
    const ids = [...this.state.expanded.keys()].filter((id) => id !== this.root.id);
    for (let i = 0; i < ids.length; i += 6) {
      if (this.controller.signal.aborted) return;
      await Promise.all(
        ids.slice(i, i + 6).map(async (id) => {
          try {
            this.known.set(id, await api.symbol(id));
          } catch {
            this.state.expanded.delete(id);
          }
        }),
      );
    }
    this.render();
  }

  close() {
    this.state.camera = this.viewport.auto ? undefined : { ...this.viewport.camera };
    this.controller.abort();
    this.viewport.close();
    clearTimeout(this.dismiss);
  }

  compute() {
    return layout(
      this.root,
      this.known,
      this.state.expanded,
      this.state.moved,
      this.state.visible,
      this.portrait.matches,
    );
  }

  render() {
    this.model = this.compute();
    const { nodes, links } = this.model;
    this.paths.clear();
    this.cards.clear();
    this.world.replaceChildren();
    for (const [key, link] of links) {
      const el = wire(link, key);
      this.world.append(el);
      this.paths.set(key, el);
    }
    positionWires(this.model, this.paths);
    for (const [id, node] of nodes) {
      const el = card(node, id === this.root.id, this.state.expanded);
      this.world.append(el);
      this.cards.set(id, el);
    }
    this.legend.replaceChildren();
    for (const [key, label] of [
      ["call", "Calls"],
      ["via", "Pointers"],
      ["data", "Data"],
    ] as const) {
      const active = this.state.visible.has(key);
      this.legend.append(
        h(
          "button",
          {
            class: "filter " + key,
            "aria-pressed": String(active),
            title: "Toggle " + label.toLowerCase(),
            onclick: () => {
              if (active) this.state.visible.delete(key);
              else this.state.visible.add(key);
              this.viewport.auto = true;
              this.render();
              this.legend
                .querySelector("." + key)
                ?.closest("button")
                ?.focus({ preventScroll: true });
            },
          },
          h("i"),
          label,
        ),
      );
    }
    const collapsed = this.state.expanded.get(this.root.id)?.every((n) => n === 0);
    this.status.textContent =
      nodes.size === 1
        ? collapsed
          ? "Links collapsed"
          : "No visible links"
        : `${nodes.size} symbols · ${links.size} ${links.size === 1 ? "link" : "links"}`;
    this.viewport.update(this.model);
  }

  move(id: number, x: number, y: number) {
    const node = this.model.nodes.get(id);
    if (!node) return;
    node.x += x;
    node.y += y;
    this.state.moved.set(id, { x: node.x, y: node.y });
    this.cards.get(id)?.setAttribute("transform", `translate(${node.x} ${node.y})`);
    positionWires(this.model, this.paths);
    this.viewport.auto = false;
    this.viewport.update(this.model);
  }

  reset() {
    Object.assign(this.state, initial(this.root.id));
    this.viewport.auto = true;
    this.render();
  }

  notify(message: string) {
    this.note.hidden = false;
    this.note.textContent = message;
    clearTimeout(this.dismiss);
    this.dismiss = window.setTimeout(() => (this.note.hidden = true), 2800);
  }

  highlight(target: EventTarget | null) {
    const el = target instanceof Element ? target : null;
    const id = Number(el?.closest(".vertex")?.getAttribute("data-id"));
    const key = el?.closest(".arc")?.getAttribute("data-key");
    const nearby = new Set([id]);
    const active = !!id || !!key;
    for (const [k, l] of this.model.links) {
      const hot = l.src.id === id || l.dst.id === id || k === key;
      if (hot) {
        nearby.add(l.src.id);
        nearby.add(l.dst.id);
      }
      const cls = this.paths.get(k)?.classList;
      cls?.toggle("dim", active && !hot);
      cls?.toggle("hot", hot);
    }
    for (const [k, v] of this.cards) v.classList.toggle("dim", active && !nearby.has(k));
    const link = key && this.model.links.get(key);
    this.status.hidden = !!link;
    if (link) {
      clearTimeout(this.dismiss);
      this.note.hidden = false;
      this.note.textContent = `${label(link.src, true)} → ${label(link.dst, true)} · ${relation(link)}`;
      this.note.dataset.hover = "yes";
    } else if (this.note.dataset.hover) {
      this.note.hidden = true;
      delete this.note.dataset.hover;
    }
  }

  pick(e: MouseEvent | KeyboardEvent) {
    if (!(e.target instanceof Element)) return;
    const key = e.target.closest(".arc")?.getAttribute("data-key");
    if (key) {
      const link = this.model.links.get(key);
      if (link?.edge) this.actions.sites(link.edge, link.src, link.dst, this.panel);
      else if (link) this.actions.open(link.dst);
      return;
    }
    const v = e.target.closest(".vertex");
    if (!v) return;
    if (e.target.closest(".node-menu")) {
      this.menu(v, e);
      return;
    }
    const id = Number(v.getAttribute("data-id"));
    const port = e.target.closest(".port");
    if (port) {
      this.expand(id, Number(port.getAttribute("data-side")), e instanceof KeyboardEvent);
      return;
    }
    const sym = this.model.nodes.get(id)?.sym;
    if (!sym) return;
    if (e.shiftKey || e.ctrlKey || e.metaKey || id === this.root.id) this.actions.open(sym);
    else this.actions.go(id);
  }

  async expand(id: number, side: number, keyboard: boolean) {
    const node = this.model.nodes.get(id);
    if (!node) return;
    if (!this.known.has(id)) {
      const card = this.cards.get(id);
      if (card?.classList.contains("busy")) return;
      card?.classList.add("busy");
      try {
        this.known.set(id, await api.symbol(id));
      } catch {
        this.notify("Could not load this symbol");
        return;
      } finally {
        card?.classList.remove("busy");
      }
      if (this.controller.signal.aborted || !this.model.nodes.has(id)) return;
    }
    const sides = this.state.expanded.get(id) ?? ([0, 0] as [number, number]);
    const count = side ? node.outgoing : node.incoming;
    sides[side] = sides[side] && sides[side] >= count ? 0 : sides[side] + batch;
    this.state.expanded.set(id, sides);
    this.render();
    const after = this.model.nodes.get(id);
    if (!after || (side ? after.outgoing : after.incoming) === 0)
      this.notify(side ? "No more outgoing links" : "No more incoming links");
    if (keyboard)
      this.cards
        .get(id)
        ?.querySelector(`.port[data-side="${side}"]`)
        ?.closest("g")
        ?.focus({ preventScroll: true });
  }

  showPopup(x: number, y: number, items: HTMLElement[]) {
    this.popup.replaceChildren(...items);
    this.popup.hidden = false;
    this.popup.onclick = () => (this.popup.hidden = true);
    const r = this.panel.getBoundingClientRect();
    this.popup.style.left = Math.max(8, Math.min(x - r.left, r.width - this.popup.offsetWidth - 8)) + "px";
    this.popup.style.top = Math.max(8, Math.min(y - r.top, r.height - this.popup.offsetHeight - 8)) + "px";
    this.popup.querySelector("button")?.focus({ preventScroll: true });
  }

  menu(v: Element, e: MouseEvent | KeyboardEvent) {
    const id = Number(v.getAttribute("data-id"));
    const s = this.model.nodes.get(id)?.sym;
    if (!s) return;
    const r = v.getBoundingClientRect();
    const entries = [h("strong", null, label(s, true))];
    if (id !== this.root.id)
      entries.push(tool("graph", "Focus symbol", () => this.actions.go(id), "Focus symbol"));
    if (s.file != null) entries.push(tool("code", "Open definition", () => this.actions.open(s), "Preview code"));
    if (["function", "global", "field"].includes(s.kind)) {
      entries.push(
        tool("impact", "Inspect impact", () => (location.hash = `#/impact/${id}/3/0`), "Inspect impact"),
      );
    }
    if (s.kind === "function") {
      entries.push(
        tool("path", "Find a path from here", () => (location.hash = "#/path/" + id), "Path from here"),
      );
      if (this.root.kind === "function" && id !== this.root.id) {
        entries.push(
          tool(
            "arrow",
            "Find paths from the center",
            () => (location.hash = `#/path/${this.root.id}/${id}/1`),
            "Paths to here",
          ),
        );
      }
    }
    if (this.state.expanded.get(id)?.some((n) => n > 0))
      entries.push(
        tool(
          "minus",
          "Collapse both sides",
          () => {
            this.state.expanded.set(id, [0, 0]);
            this.render();
          },
          "Collapse links",
        ),
      );
    this.showPopup(
      e instanceof MouseEvent ? e.clientX : r.right,
      e instanceof MouseEvent ? e.clientY : r.top,
      entries,
    );
  }
}
