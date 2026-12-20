import * as api from "./api.ts";
import { h } from "./dom.ts";
import { kindName, label } from "./names.ts";

export function search(
  input: HTMLInputElement,
  list: HTMLUListElement,
  go: (id: number, hit: api.Hit) => void,
  kind: "" | "function" | "target" = "",
) {
  let hits: api.Hit[] = [];
  let selected = 0;
  let asked = 0;
  const close = () => {
    list.hidden = true;
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
  };
  const pick = (i: number) => {
    const hit = hits[i];
    if (!hit) return;
    input.value = "";
    hits = [];
    close();
    input.blur();
    go(hit.id, hit);
  };
  const select = (i: number) => {
    selected = Math.max(0, Math.min(hits.length - 1, i));
    for (const [j, li] of [...list.children].entries()) {
      li.setAttribute("aria-selected", String(j === selected));
      if (j === selected) {
        li.scrollIntoView({ block: "nearest" });
        input.setAttribute("aria-activedescendant", li.id);
      }
    }
  };
  const show = (q: string) => {
    list.replaceChildren();
    if (!hits.length) {
      list.append(
        h("li", { class: "empty", role: "option", "aria-disabled": "true" }, `Nothing called ${q}`),
      );
    }
    hits.forEach((hit, i) => {
      const where = hit.path ? `${hit.path}${hit.line ? `:${hit.line}` : ""}` : "outside the project";
      const category = hit.parent ? `${kindName(hit.kind)} in ${hit.parent}` : kindName(hit.kind);
      list.append(
        h(
          "li",
          {
            id: `${input.id}-hit-${i}`,
            role: "option",
            onmousedown: (e: MouseEvent) => e.preventDefault(),
            onclick: () => pick(i),
            onmousemove: () => selected !== i && select(i),
          },
          h("span", { class: "name" }, emphasise(label(hit, kind === "target"), q.replace(/::|->/g, "."))),
          h("span", { class: "kind" }, category),
          h("span", { class: "where" }, where),
        ),
      );
    });
    list.hidden = false;
    input.setAttribute("aria-expanded", "true");
    select(0);
  };
  async function lookup() {
    const q = input.value.trim();
    const n = ++asked;
    hits = [];
    close();
    if (!q) return;
    try {
      const found = await api.search(q, kind);
      if (n !== asked) return;
      hits = found;
      if (document.activeElement !== input) return;
      show(q);
    } catch {
      if (n === asked) close();
    }
  }
  input.addEventListener("input", lookup);
  input.addEventListener("indexchange", lookup);
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      if (list.hidden) return;
      e.preventDefault();
      select(selected + (e.key === "ArrowDown" ? 1 : -1));
    } else if (e.key === "Enter") {
      e.preventDefault();
      pick(selected);
    } else if (e.key === "Escape") {
      if (!list.hidden) close();
      else {
        input.value = "";
        input.blur();
      }
    }
  });
  input.addEventListener("blur", close);
  input.addEventListener("focus", () => {
    if (hits.length) {
      list.hidden = false;
      input.setAttribute("aria-expanded", "true");
    }
  });
  if (kind) return;
  document.addEventListener("keydown", (e) => {
    if (e.key !== "/" || e.ctrlKey || e.metaKey || e.altKey) return;
    const t = e.target as HTMLElement;
    if (t.closest("input, textarea, [contenteditable]")) return;
    e.preventDefault();
    input.focus();
    input.select();
  });
}

function emphasise(name: string, q: string) {
  const at = name.toLowerCase().indexOf(q.toLowerCase());
  if (at < 0) return [name];
  return [name.slice(0, at), h("mark", null, name.slice(at, at + q.length)), name.slice(at + q.length)];
}
