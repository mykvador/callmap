// @ts-check
import { h, svg, perFrame } from "./dom.js";
import { tool } from "./icons.js";
import { bounds, height, width } from "./flow-model.js";

/**
 * @typedef {import("./flow-model.js").Layout} Layout
 * @typedef {import("./flow-model.js").Point} Point
 * @typedef {{ x:number, y:number, z:number }} Camera
 * @typedef {Point & { start:Point, node?:number, dragged:boolean }} Drag
 */

/** @param {number} v */
const scale = (v) => Math.max(0.08, Math.min(2.8, v));

/** @param {Point} a @param {Point} b */
const distance = (a, b) => Math.hypot(a.x - b.x, a.y - b.y);

export class Viewport {
  /**
   * @param {HTMLElement} area
   * @param {SVGElement} scene
   * @param {SVGElement} world
   * @param {(id:number,dx:number,dy:number)=>void} moveNode
   */
  constructor(area, scene, world, moveNode) {
    this.area = area;
    this.world = world;
    this.moveNode = moveNode;
    this.camera = { x: 0, y: 0, z: 1 };
    this.auto = true;
    /** @type {Layout | undefined} */
    this.model = undefined;
    this.mini = /** @type {SVGSVGElement} */ (svg("svg", { class: "minimap", "aria-label": "Map overview" }));
    this.window = svg("rect", { class: "visible", rx: 5 });
    this.value = h("button", { class: "scale", onclick: () => this.zoom(1), title: "Actual size" }, "100%");
    this.controls = h(
      "div",
      { class: "zoom" },
      tool("minus", "Zoom out", () => this.zoom(this.camera.z / 1.24)),
      this.value,
      tool("plus", "Zoom in", () => this.zoom(this.camera.z * 1.24)),
      tool("fit", "Fit to view (F)", () => this.fit()),
    );
    area.append(this.mini, this.controls);
    this.mini.onclick = (e) => {
      const m = this.mini.getScreenCTM();
      if (!m) return;
      const p = new DOMPoint(e.clientX, e.clientY).matrixTransform(m.inverse());
      this.center(p, this.camera.z);
    };
    this.resize = new ResizeObserver(() => {
      const [w, h] = [area.clientWidth, area.clientHeight];
      if (!w || !h) return;
      if (this.auto) this.fit();
      else {
        if (this.w && this.h) {
          this.camera.x += (w - this.w) / 2;
          this.camera.y += (h - this.h) / 2;
        }
        this.paint();
      }
      this.w = w;
      this.h = h;
    });
    this.w = area.clientWidth;
    this.h = area.clientHeight;
    this.resize.observe(area);
    this.request = perFrame(() => this.paint());
    /** @type {Map<number, Drag>} */
    this.points = new Map();
    this.suppress = false;
    scene.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const d = e.deltaY * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 100 : 1);
        this.zoom(this.camera.z * Math.exp(-Math.max(-250, Math.min(250, d)) * 0.0018), this.local(e));
      },
      { passive: false },
    );
    scene.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || !(e.target instanceof Element)) return;
      this.suppress = false;
      const p = this.local(e);
      const node = Number(e.target.closest(".card")?.parentElement?.getAttribute("data-id"));
      this.points.set(e.pointerId, { ...p, start: p, node, dragged: false });
    });
    scene.addEventListener("pointermove", (e) => {
      const prev = this.points.get(e.pointerId);
      if (!prev) return;
      const p = this.local(e);
      if (!prev.dragged && distance(prev.start, p) < 4 && this.points.size < 2) return;
      if (!prev.dragged) scene.setPointerCapture(e.pointerId);
      this.suppress = true;
      prev.dragged = true;
      area.classList.add("dragging");
      const other = [...this.points.values()].find((q) => q !== prev);
      if (other) {
        const ratio = distance(p, other) / Math.max(1, distance(prev, other));
        this.zoom(this.camera.z * ratio, other);
        prev.node = other.node = 0;
      } else if (prev.node) {
        this.moveNode(prev.node, (p.x - prev.x) / this.camera.z, (p.y - prev.y) / this.camera.z);
      } else this.pan(p.x - prev.x, p.y - prev.y);
      Object.assign(prev, p);
    });
    /** @param {PointerEvent} e */
    const done = (e) => {
      this.points.delete(e.pointerId);
      if (!this.points.size) area.classList.remove("dragging");
    };
    for (const type of /** @type {const} */ (["pointercancel", "pointerup", "lostpointercapture"]))
      scene.addEventListener(type, done);
    scene.addEventListener(
      "click",
      (e) => {
        if (this.suppress && e.detail) e.stopImmediatePropagation();
        this.suppress = false;
      },
      true,
    );
    scene.addEventListener("keydown", (e) => {
      if (e.altKey || e.ctrlKey || e.metaKey) return;
      switch (e.key) {
        case "ArrowLeft":
          this.pan(45, 0);
          break;
        case "ArrowRight":
          this.pan(-45, 0);
          break;
        case "ArrowUp":
          this.pan(0, 45);
          break;
        case "ArrowDown":
          this.pan(0, -45);
          break;
        case "-":
          this.zoom(this.camera.z / 1.2);
          break;
        case "+":
        case "=":
          this.zoom(this.camera.z * 1.2);
          break;
        case "0":
          this.fit();
          break;
        default:
          return;
      }
      e.preventDefault();
    });
  }

  /** @param {MouseEvent} e */
  local(e) {
    const r = this.area.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  }

  /** @param {Layout} model */
  update(model) {
    this.model = model;
    const r = bounds(model);
    this.mini.setAttribute("viewBox", `${r.left} ${r.top} ${r.width} ${r.height}`);
    this.mini.classList.toggle(
      "active",
      model.nodes.size > 8 || r.width * this.camera.z > this.area.clientWidth * 1.3,
    );
    this.mini.replaceChildren();
    for (const n of model.nodes.values()) {
      this.mini.append(svg("rect", { x: n.x - width / 2, y: n.y - height / 2, width, height, rx: 12 }));
    }
    this.mini.append(this.window);
    if (this.auto) this.fit();
    else this.paint();
  }

  fit() {
    if (!this.model || !this.area.clientWidth || !this.area.clientHeight) return;
    const r = bounds(this.model);
    const z = Math.min(1.16, (this.area.clientWidth - 24) / r.width, (this.area.clientHeight - 96) / r.height);
    this.center({ x: r.left + r.width / 2, y: r.top + r.height / 2 }, Math.max(0.08, z));
    this.auto = true;
  }

  /** @param {Point} p @param {number} z */
  center(p, z) {
    this.auto = false;
    this.camera = {
      z,
      x: this.area.clientWidth / 2 - p.x * z,
      y: this.area.clientHeight / 2 - p.y * z - (this.area.clientWidth < 515 ? 0 : 8),
    };
    this.paint();
  }

  /** @param {number} value @param {Point} [origin] */
  zoom(value, origin) {
    this.auto = false;
    const { x, y, z } = this.camera;
    const p = origin ?? { x: this.area.clientWidth / 2, y: this.area.clientHeight / 2 };
    const k = scale(value) / z;
    this.camera = { x: p.x + (x - p.x) * k, y: p.y + (y - p.y) * k, z: scale(value) };
    this.request();
  }

  /** @param {number} dx @param {number} dy */
  pan(dx, dy) {
    this.auto = false;
    this.camera.x += dx;
    this.camera.y += dy;
    this.request();
  }

  paint() {
    const { x, y, z } = this.camera;
    this.value.textContent = Math.round(100 * z) + "%";
    this.world.setAttribute("transform", `translate(${x} ${y}) scale(${z})`);
    this.area.style.backgroundPosition = `${x}px ${y}px`;
    this.window.setAttribute("x", String(-x / z));
    this.window.setAttribute("y", String(-y / z));
    this.window.setAttribute("width", String(this.area.clientWidth / z));
    this.window.setAttribute("height", String(this.area.clientHeight / z));
  }

  close() {
    this.resize.disconnect();
  }
}
