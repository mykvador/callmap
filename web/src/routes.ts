import type { Hop } from "./api.ts";
import { h } from "./dom.ts";

export function branches(routes: Hop[][]) {
  const counts = new Map<number, number>();
  for (const route of routes) {
    const ids = new Set(route.slice(1, -1).map(({ sym }) => sym.id));
    for (const id of ids) counts.set(id, (counts.get(id) ?? 0) + 1);
  }
  return routes.map((path) => {
    let count = routes.length;
    let name = "";
    for (const { sym } of path.slice(1, -1)) {
      const used = counts.get(sym.id)!;
      if (used < count) {
        name = sym.name;
        count = used;
      }
    }
    return name;
  });
}

export function searchButton(label: string, search: () => Promise<void>) {
  const button = h("button", { class: "more-paths" }, label);
  button.onclick = async () => {
    button.disabled = true;
    button.textContent = "Searching…";
    try {
      await search();
    } catch {
      button.textContent = "Retry search";
      button.disabled = false;
    }
  };
  return button;
}

export function routeTabs(
  routes: Hop[][],
  active: number,
  choose: (i: number) => void,
  more?: () => Promise<void>,
) {
  const tabs = h("div", { class: "route-tabs", "aria-label": "Alternative paths", role: "group" });
  if (routes.length < 2) return tabs;
  const labels = branches(routes);
  routes.forEach((route, i) => {
    const path = route.map((hop) => hop.sym.name).join(" → ");
    const count = route.length - 1;
    const kind = route.some((hop) => hop.via) ? "possible" : "direct";
    tabs.append(h(
      "button",
      {
        title: path,
        "aria-label": "Path " + (i + 1) + ", " + path,
        "aria-pressed": String(i === active),
        onclick: () => choose(i),
      },
      "Path " + (i + 1),
      h("span", null, kind + " · " + count + (count === 1 ? " step" : " steps")),
      labels[i] ? h("small", null, labels[i]) : null,
    ));
  });
  if (more) tabs.append(searchButton("More paths", more));
  return tabs;
}
