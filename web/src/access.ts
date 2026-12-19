import { h } from "./dom.ts";

const modes = [
  ["any", "Any access"],
  ["write", "Writes"],
  ["read", "Reads"],
  ["read-only", "Only reads"],
  ["update", "Reads and writes at once"],
  ["address", "Takes address"],
];

export function accessFilter() {
  const value = new URLSearchParams(location.hash.split("?")[1]).get("access");
  const select = h(
    "select",
    { "aria-label": "Access type", hidden: true },
    modes.map(([key, title]) => h("option", { value: key, selected: value === key }, title)),
  );
  return {
    select,
    setTarget(kind?: string) {
      select.hidden = kind !== "field" && kind !== "global";
    },
    get value() {
      return select.hidden ? "any" : select.value;
    },
    get query() {
      return this.value === "any" ? "" : "?access=" + this.value;
    },
  };
}
