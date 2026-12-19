import type { CodeView } from "./code.ts";
import { h } from "./dom.ts";
import { icon, tool } from "./icons.ts";

export type Match = { start: number; end: number; line: number };

export function matches(text: string, query: string, exact: boolean) {
  if (!query) return [];
  const pattern = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), exact ? "gu" : "giu");
  const hits: Match[] = [];
  let line = 1;
  let newline = text.indexOf("\n");
  for (const match of text.matchAll(pattern)) {
    while (newline >= 0 && newline < match.index) {
      line++;
      newline = text.indexOf("\n", newline + 1);
    }
    hits.push({ start: match.index, end: match.index + match[0].length, line });
    if (hits.length === 50000) break;
  }
  return hits;
}

export class Find {
  private code: CodeView;
  private view: () => void;
  private input = h("input", {
    type: "text",
    placeholder: "Find in file or :line",
    spellcheck: "false",
    "aria-label": "Find in file or jump to line",
  });
  private status = h("span", { role: "status" });
  private matchCase = h("button", { title: "Match case", "aria-pressed": "false" }, "Aa");
  private current = -1;
  private hits: Match[] = [];
  readonly button = tool("search", "Find in file (Ctrl F)", () => this.open());
  readonly bar = h(
    "div",
    { class: "file-find", hidden: true },
    icon("search", 15),
    this.input,
    this.status,
    this.matchCase,
    tool("back", "Previous match", () => this.next(-1)),
    tool("arrow", "Next match", () => this.next(1)),
    tool("close", "Close find", () => this.close()),
  );

  constructor(code: CodeView, show: () => void) {
    this.code = code;
    this.view = show;
    this.input.oninput = () => this.search();
    this.matchCase.onclick = () => {
      this.matchCase.setAttribute("aria-pressed", String(!this.exact));
      this.search();
    };
    this.input.onkeydown = (e) => {
      if (e.key === "Enter") this.next(e.shiftKey ? -1 : 1);
      else if (e.key === "Escape") this.close();
      else return;
      e.preventDefault();
      e.stopPropagation();
    };
  }

  private get exact() {
    return this.matchCase.getAttribute("aria-pressed") === "true";
  }

  open(jump = false) {
    if (!this.code.file) return;
    this.view();
    this.bar.hidden = false;
    const selected = window.getSelection();
    if (jump) this.input.value = ":";
    else if (
      selected?.anchorNode &&
      this.code.el.contains(selected.anchorNode) &&
      selected.toString().length < 120 &&
      !selected.isCollapsed
    ) {
      this.input.value = selected.toString();
    }
    this.input.focus();
    if (jump) this.input.setSelectionRange(1, 1);
    else this.input.select();
    this.search();
  }

  close() {
    this.bar.hidden = true;
    this.code.highlight([], -1);
    this.button.focus({ preventScroll: true });
  }

  refresh() {
    if (!this.bar.hidden) this.search();
  }

  private search() {
    const query = this.input.value;
    const file = this.code.file;
    if (!file) return;
    this.hits = [];
    this.current = -1;
    if (/^:\d*$/.test(query)) {
      this.code.highlight([], -1);
      const line = Number(query.slice(1));
      const count = this.code.starts.length - 1;
      this.status.textContent = "1–" + count;
      if (line > 0 && line <= count) {
        this.code.mark = line;
        this.code.scroll(line);
        this.code.render(true);
      }
      return;
    }
    this.hits = matches(file.text, query, this.exact);
    const i = this.hits.findIndex((h) => h.line >= this.code.mark);
    this.next(Math.max(0, i) + 1);
  }

  private next(step: number) {
    if (/^:\d*$/.test(this.input.value)) {
      if (this.input.value.length > 1) this.close();
      return;
    }
    const n = this.hits.length;
    this.current = n ? (this.current + step + n) % n : -1;
    this.status.textContent = this.input.value ? `${this.current + 1}/${n}${n === 50000 ? "+" : ""}` : "";
    this.code.highlight(this.hits, this.current);
  }
}
