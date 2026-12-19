import type { Match } from "./find.ts";
import type { FileView } from "./api.ts";
import { lexLine } from "./clex.ts";
import { escape, perFrame } from "./dom.ts";
const LINE = 20;
const OVERSCAN = 30;
const CLASS = ["", "cm", "st", "nu", "kw", "pp"];

export class CodeView {
  el: HTMLElement;
  sheet: HTMLDivElement;
  window: HTMLDivElement;
  file: FileView | null;
  starts: number[];
  comment: Uint8Array;
  focus: number;
  mark: number;
  range: number[];
  pendingLine: number;
  private results = new Map<number, Match[]>();
  private current: Match | undefined;

  constructor(el: HTMLElement, go: (symbol: number) => void) {
    this.el = el;
    this.sheet = document.createElement("div");
    this.sheet.className = "sheet";
    this.window = document.createElement("div");
    this.window.className = "window";
    this.sheet.append(this.window);
    this.file = null;
    this.starts = [];
    this.comment = new Uint8Array(0);
    this.focus = -1;
    this.mark = -1;
    this.range = [-1, -1];
    const render = perFrame(() => this.render(false));
    el.addEventListener("scroll", render, { passive: true });
    this.pendingLine = 0;
    new ResizeObserver(() => {
      if (this.pendingLine && el.clientHeight) this.scroll(this.pendingLine);
      render();
    }).observe(el);
    el.addEventListener("click", (e) => {
      const ref = (e.target as HTMLElement).closest(".ref");
      if (!ref || !(ref instanceof HTMLElement)) return;
      if (!window.getSelection()?.isCollapsed) return;
      go(Number(ref.dataset.sym));
    });
  }

  show(file: FileView, line: number, focus: number) {
    if (this.file !== file) {
      this.file = file;
      this.index(file.text);
      this.el.replaceChildren(this.sheet);
    }
    this.focus = focus;
    this.mark = line;
    this.render(true);
    this.scroll(line);
  }

  scroll(line: number) {
    this.pendingLine = this.el.clientHeight ? 0 : line;
    if (line > 0) {
      const top = (line - 1) * LINE - Math.round(this.el.clientHeight / 3);
      this.el.scrollTop = Math.max(0, top);
    } else {
      this.el.scrollTop = 0;
    }
    this.el.scrollLeft = 0;
  }

  highlight(hits: Match[], index: number) {
    if (hits[index] && this.current && this.results.get(hits[index].line)?.includes(hits[index])) {
      this.current = hits[index];
    } else {
      this.current = hits[index];
      this.results.clear();
      for (const hit of hits) {
        const row = this.results.get(hit.line) ?? [];
        row.push(hit);
        this.results.set(hit.line, row);
      }
    }
    if (this.current) this.scroll(this.current.line);
    this.render(true);
    this.el.querySelector(".match.here")?.scrollIntoView({ block: "nearest", inline: "center" });
  }

  setFocus(focus: number) {
    if (focus === this.focus) return;
    this.focus = focus;
    this.render(true);
  }

  clear() {
    this.file = null;
    this.el.replaceChildren();
  }

  index(text: string) {
    const starts = [0];
    for (let i = text.indexOf("\n"); i >= 0; i = text.indexOf("\n", i + 1)) starts.push(i + 1);
    if (starts[starts.length - 1] !== text.length || text.length === 0) starts.push(text.length + 1);
    this.starts = starts;
    const lines = starts.length - 1;
    const comment = new Uint8Array(lines + 1);
    let widest = 0;
    let state = false;
    for (let i = 0; i < lines; i++) {
      comment[i] = state ? 1 : 0;
      const line = this.line(i);
      state = lexLine(line, state, null);
      widest = Math.max(widest, columns(line));
    }
    this.comment = comment;
    const digits = String(lines).length;
    this.sheet.style.setProperty("--gutter", `calc(${Math.max(digits, 3)}ch + 24px)`);
    this.sheet.style.height = `${lines * LINE}px`;
    this.sheet.style.width = `calc(${Math.max(digits, 3)}ch + 48px + ${widest}ch)`;
    this.range = [-1, -1];
  }

  line(i: number) {
    const text = (this.file as FileView).text;
    let end = this.starts[i + 1] - 1;
    if (end > this.starts[i] && text.charCodeAt(end - 1) === 13) end--;
    return text.slice(this.starts[i], end);
  }

  render(force: boolean) {
    const file = this.file;
    if (!file) return;
    const lines = this.starts.length - 1;
    const first = Math.max(0, Math.floor(this.el.scrollTop / LINE) - OVERSCAN);
    const last = Math.min(lines, Math.ceil((this.el.scrollTop + this.el.clientHeight) / LINE) + OVERSCAN);
    if (!force && first >= this.range[0] && last <= this.range[1]) return;
    const from = Math.max(0, first - OVERSCAN);
    const to = Math.min(lines, last + OVERSCAN);
    this.range = [from, to];
    const refs = file.refs;
    let r = firstRef(refs, this.starts[from]);
    let html = "";
    for (let i = from; i < to; i++) {
      const text = this.line(i);
      const start = this.starts[i];
      const cls = new Uint8Array(text.length);
      lexLine(text, this.comment[i] === 1, cls);
      const ref = new Int32Array(text.length).fill(-1);
      while (r < refs.length && refs[r] < start) r += 4;
      for (let k = r; k < refs.length && refs[k] < start + text.length; k += 4) {
        ref.fill(k, refs[k] - start, Math.min(text.length, refs[k] - start + refs[k + 1]));
      }
      html += `<div class="row${i + 1 === this.mark ? " at" : ""}"><span class="ln">${i + 1}</span><span class="src">`;
      const found = this.results.get(i + 1);
      const mask = found ? new Uint8Array(text.length) : undefined;
      if (mask && found)
        for (const hit of found) mask.fill(hit === this.current ? 2 : 1, hit.start - start, hit.end - start);
      html += this.spans(text, cls, ref, mask);
      html += "</span></div>";
    }
    this.window.style.transform = `translateY(${from * LINE}px)`;
    this.window.innerHTML = html;
  }

  spans(text: string, cls: Uint8Array, ref: Int32Array, mask?: Uint8Array) {
    const file = this.file as FileView;
    let out = "";
    let i = 0;
    while (i < text.length) {
      let j = i + 1;
      while (j < text.length && cls[j] === cls[i] && ref[j] === ref[i] && mask?.[j] === mask?.[i]) j++;
      let piece = escape(text.slice(i, j));
      if (mask?.[i]) piece = '<mark class="match' + (mask[i] === 2 ? " here" : "") + '">' + piece + "</mark>";
      const k = ref[i];
      if (k >= 0) {
        const sym = file.refs[k + 2];
        const role = file.refs[k + 3];
        const info = file.symbols[sym];
        let c = "ref";
        if (info) c += ` k-${info[1]}`;
        if (role & 1) c += " def";
        if (sym === this.focus) c += " hl";
        out += `<span class="${c}" data-sym="${sym}">${piece}</span>`;
      } else if (cls[i]) {
        out += `<span class="${CLASS[cls[i]]}">${piece}</span>`;
      } else {
        out += piece;
      }
      i = j;
    }
    return out;
  }
}

function firstRef(refs: number[], offset: number) {
  let lo = 0;
  let hi = refs.length / 4;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (refs[mid * 4] < offset) lo = mid + 1;
    else hi = mid;
  }
  return lo * 4;
}

function columns(line: string) {
  let col = 0;
  for (let i = 0; i < line.length; i++) col = line.charCodeAt(i) === 9 ? (col + 8) & ~7 : col + 1;
  return col;
}
