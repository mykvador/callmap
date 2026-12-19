// @ts-check
import * as api from "./api.js";
import { h } from "./dom.js";
import { kindName, label } from "./names.js";

/**
 * @param {HTMLInputElement} input
 * @param {HTMLUListElement} list
 * @param {(id: number, hit: api.Hit) => void} go
 * @param {boolean} [functions]
 */
export function search(input, list, go, functions = false) {
  /** @type {api.Hit[]} */
  let hits = [];
  let selected = 0;
  // Answers can arrive out of order; only the newest question counts.
  let asked = 0;

  const close = () => {
    list.hidden = true;
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
  };

  const pick = (/** @type {number} */ i) => {
    const hit = hits[i];
    if (!hit) return;
    input.value = "";
    hits = [];
    close();
    input.blur();
    go(hit.id, hit);
  };

  const select = (/** @type {number} */ i) => {
    selected = Math.max(0, Math.min(hits.length - 1, i));
    for (const [j, li] of [...list.children].entries()) {
      li.setAttribute("aria-selected", String(j === selected));
      if (j === selected) {
        li.scrollIntoView({ block: "nearest" });
        input.setAttribute("aria-activedescendant", li.id);
      }
    }
  };

  const show = (/** @type {string} */ q) => {
    list.replaceChildren();
    if (!hits.length) {
      list.append(h("li", { class: "empty", role: "option", "aria-disabled": "true" }, `Nothing called ${q}`));
    }
    hits.forEach((hit, i) => {
      const where = hit.path ? `${hit.path}${hit.line ? `:${hit.line}` : ""}` : "outside the project";
      const kind = hit.parent ? `${kindName(hit.kind)} in ${hit.parent}` : kindName(hit.kind);
      list.append(
        h(
          "li",
          {
            id: `${input.id}-hit-${i}`,
            role: "option",
            onmousedown: (/** @type {MouseEvent} */ e) => e.preventDefault(),
            onclick: () => pick(i),
            onmousemove: () => selected !== i && select(i),
          },
          h("span", { class: "name" }, emphasise(label(hit), q)),
          h("span", { class: "kind" }, kind),
          h("span", { class: "where" }, where),
        ),
      );
    });
    list.hidden = false;
    input.setAttribute("aria-expanded", "true");
    select(0);
  };

  input.addEventListener("input", async () => {
    const q = input.value.trim();
    const n = ++asked;
    hits = [];
    close();
    if (!q) {
      hits = [];
      close();
      return;
    }
    try {
      const found = await api.search(q,functions ? "function" : "");
      if (n !== asked) return;
      hits = functions ? found.filter((hit) => hit.kind === "function") : found;
      show(q);
    } catch {
      if (n === asked) close();
    }
  });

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

  if (functions) return;
  document.addEventListener("keydown", (e) => {
    if (e.key !== "/" || e.ctrlKey || e.metaKey || e.altKey) return;
    const t = /** @type {HTMLElement} */ (e.target);
    if (t.closest("input, textarea, [contenteditable]")) return;
    e.preventDefault();
    input.focus();
    input.select();
  });
}

/**
 * The name with the typed part marked.
 * @param {string} name
 * @param {string} q
 */
function emphasise(name, q) {
  const at = name.toLowerCase().indexOf(q.toLowerCase());
  if (at < 0) return [name];
  return [name.slice(0, at), h("mark", null, name.slice(at, at + q.length)), name.slice(at + q.length)];
}
