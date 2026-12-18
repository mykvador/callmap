// @ts-check
import { h } from "./dom.js";

/** @typedef {import("./api.js").TreeEntry} TreeEntry */

/**
 * @typedef {{ name: string, path: string, dirs: Map<string, Dir>, files: { name: string, entry: TreeEntry }[] }} Dir
 */

export class Files {
  /**
   * @param {HTMLElement} el
   * @param {(entry: TreeEntry) => void} open
   */
  constructor(el, open) {
    this.el = el;
    this.open = open;
    /** @type {Dir | null} */
    this.root = null;
    /** @type {Set<string>} */
    this.expanded = new Set();
    this.current = -1;
  }

  /** @param {TreeEntry[]} entries */
  load(entries) {
    /** @type {Dir} */
    const root = { name: "", path: "", dirs: new Map(), files: [] };
    for (const entry of entries) {
      const parts = entry[2].split("/");
      let dir = root;
      for (let i = 0; i < parts.length - 1; i++) {
        let next = dir.dirs.get(parts[i]);
        if (!next) {
          next = { name: parts[i], path: parts.slice(0, i + 1).join("/"), dirs: new Map(), files: [] };
          dir.dirs.set(parts[i], next);
        }
        dir = next;
      }
      dir.files.push({ name: parts[parts.length - 1], entry });
    }
    // A single top directory says nothing; open it.
    let top = root;
    while (top.files.length === 0 && top.dirs.size === 1) {
      top = /** @type {Dir} */ (top.dirs.values().next().value);
      this.expanded.add(top.path);
    }
    this.root = root;
    this.render();
  }

  /**
   * Marks the file being read and opens the directories above it.
   * @param {number} file
   * @param {string} [path]
   */
  select(file, path) {
    this.current = file;
    if (path) {
      const parts = path.split("/");
      for (let i = 1; i < parts.length; i++) this.expanded.add(parts.slice(0, i).join("/"));
    }
    this.render();
  }

  render() {
    if (!this.root) return;
    const scroll = this.el.scrollTop;
    this.el.replaceChildren(this.dir(this.root, 0));
    this.el.scrollTop = scroll;
  }

  /**
   * @param {Dir} dir
   * @param {number} depth
   */
  dir(dir, depth) {
    const ul = h("ul", { role: depth ? "group" : "tree" });
    const dirs = [...dir.dirs.values()].sort((a, b) => a.name.localeCompare(b.name));
    for (const d of dirs) {
      const open = this.expanded.has(d.path);
      const button = h(
        "button",
        {
          class: "dir",
          style: `--depth: ${depth}`,
          "aria-expanded": String(open),
          onclick: () => {
            if (open) this.expanded.delete(d.path);
            else this.expanded.add(d.path);
            this.render();
          },
        },
        `${d.name}/`,
      );
      ul.append(h("li", { role: "treeitem" }, button, open ? this.dir(d, depth + 1) : null));
    }
    for (const f of dir.files) {
      const current = f.entry[0] === this.current;
      ul.append(
        h(
          "li",
          { role: "treeitem" },
          h(
            "button",
            {
              class: "file",
              style: `--depth: ${depth}`,
              "aria-current": current ? "true" : null,
              title: f.entry[2],
              onclick: () => this.open(f.entry),
            },
            f.name,
          ),
        ),
      );
    }
    return ul;
  }
}
