import { h } from "./dom.ts";
import { icon, tool } from "./icons.ts";

export type Choice = {
  name: string;
  detail?: string;
  glyph: Parameters<typeof icon>[0];
  key?: string;
  run: () => void;
};

export function palette() {
  const input = h("input", { type: "search", autocomplete: "off", spellcheck: "false" });
  const list = h("div", { class: "choices", role: "listbox", id: "choices" });
  const foot = h(
    "footer",
    null,
    h("kbd", null, "↑ ↓"),
    "Navigate",
    h("kbd", null, "Enter"),
    "Open",
    h("kbd", null, "Esc"),
    "Close",
  );
  const dialog = h(
    "dialog",
    { class: "palette" },
    h(
      "div",
      { class: "palette-query" },
      icon("search", 20),
      input,
      tool("close", "Close actions", () => dialog.close()),
    ),
    list,
    foot,
  );
  document.body.append(dialog);
  let choices: Choice[] = [];
  let matches: Choice[] = [];
  let empty = "";
  let at = 0;

  function select(index: number) {
    at = Math.max(0, Math.min(index, matches.length - 1));
    list.querySelectorAll("button").forEach((button, i) => {
      button.setAttribute("aria-selected", String(i === at));
      if (i === at) {
        input.setAttribute("aria-activedescendant", button.id);
        button.scrollIntoView({ block: "nearest" });
      }
    });
  }

  function pick(index: number) {
    const choice = matches[index];
    if (!choice) return;
    dialog.close();
    choice.run();
  }

  function render() {
    const terms = input.value.toLowerCase().trim().split(/\s+/);
    matches = choices
      .filter((c) => {
        const text = [c.name, c.detail, c.key].join(" ").toLowerCase();
        return terms.every((term) => text.includes(term));
      })
      .slice(0, 100);
    list.replaceChildren();
    input.removeAttribute("aria-activedescendant");
    if (!matches.length) list.append(h("p", null, choices.length ? "No matches" : empty));
    for (const [i, choice] of matches.entries()) {
      const button = h(
        "button",
        {
          role: "option",
          id: "choice-" + i,
          tabindex: -1,
          onclick: () => pick(i),
          onpointermove: () => at !== i && select(i),
        },
        icon(choice.glyph, 17),
        h("span", null, choice.name, choice.detail ? h("small", null, choice.detail) : null),
        choice.key ? h("kbd", null, choice.key) : null,
      );
      list.append(button);
    }
    select(0);
  }

  input.oninput = render;
  input.setAttribute("role", "combobox");
  input.setAttribute("aria-controls", list.id);
  input.setAttribute("aria-expanded", "true");
  input.onkeydown = (e) => {
    if (e.key === "Enter") pick(at);
    else if (e.key === "ArrowUp") select(at - 1);
    else if (e.key === "ArrowDown") select(at + 1);
    else return;
    e.preventDefault();
  };
  dialog.onclick = (e) => {
    if (e.target === dialog) dialog.close();
  };

  return (title: string, options: Choice[], message = "No entries") => {
    choices = options;
    empty = message;
    dialog.setAttribute("aria-label", title);
    input.setAttribute("aria-label", title);
    input.placeholder = title;
    input.value = "";
    if (!dialog.open) dialog.showModal();
    input.focus();
    render();
  };
}
