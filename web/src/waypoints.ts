import * as api from "./api.ts";
import { h } from "./dom.ts";
import { search } from "./search.ts";

export function readIds(value: string | null, limit: number) {
  const ids = (value ?? "").split(",").map(Number);
  return [...new Set(ids.filter((id) => Number.isSafeInteger(id) && id > 0))].slice(0, limit);
}

export function waypoints(params: URLSearchParams, changed: () => void) {
  const ids = readIds(params.get("via"), 8);
  const symbols = new Map<number, api.Hit>();
  const tags = h("div", { class: "stops" });
  const input = h("input", {
    id: "via",
    autocomplete: "off",
    type: "search",
    spellcheck: "false",
    role: "combobox",
    placeholder: "Function along the path",
    "aria-expanded": "false",
    "aria-autocomplete": "list",
    "aria-controls": "via-results",
  });
  const results = h("ul", { id: "via-results", role: "listbox", class: "results", hidden: true });
  const add = h(
    "button",
    { class: "add-stop", "aria-controls": "via-editor", "aria-expanded": "false" },
    "+ Add stop",
  );
  const editor = h(
    "div",
    { class: "endpoint", id: "via-editor", hidden: true },
    h("label", { for: "via" }, "Via"),
    h("div", { class: "search" }, input, results),
    h("button", { title: "Cancel", "aria-label": "Cancel stop" }, "×"),
  );
  const show = (visible: boolean) => {
    editor.hidden = !visible;
    add.setAttribute("aria-expanded", String(visible));
    if (visible) input.focus();
    else input.value = "";
  };
  function render() {
    add.hidden = ids.length === 8;
    tags.replaceChildren(
      ...ids.map((id, i) => {
        const sym = symbols.get(id);
        const name = sym?.name ?? "#" + id;
        return h(
          "button",
          {
            "aria-label": "Remove " + name,
            title: sym?.path ? name + " · " + sym.path + ":" + sym.line : name,
            onclick: () => {
              ids.splice(i, 1);
              render();
              changed();
            },
          },
          h("span", null, "Via " + (i + 1)),
          h("b", null, name),
          "×",
        );
      }),
    );
  }
  add.onclick = () => show(!!editor.hidden);
  editor.querySelector("button")!.onclick = () => {
    show(false);
    add.focus();
  };
  input.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && results.hidden) {
      show(false);
      add.focus();
    }
  });
  search(
    input,
    results,
    (id, sym) => {
      if (!ids.includes(id)) ids.push(id);
      symbols.set(id, sym);
      show(false);
      render();
      changed();
    },
    "function",
  );
  render();
  return {
    ids,
    add,
    tags,
    editor,
    async load() {
      const entries = await Promise.all(ids.map((id) => api.brief(id)));
      for (const sym of entries) symbols.set(sym.id, sym);
      render();
    },
    reverse() {
      ids.reverse();
      render();
    },
    ready() {
      if (!editor.hidden && input.value.trim()) {
        input.focus();
        return false;
      }
      show(false);
      return true;
    },
  };
}
