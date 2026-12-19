import type { Sym } from "./api.ts";
import type { Scene } from "./canvas.ts";
import type { Point, Relation } from "./flow-model.ts";

type Place = Pick<Sym, "id" | "name" | "kind" | "path" | "line" | "parent">;
type Layout = {
  expanded: [number, [number, number]][];
  moved: [number, Point][];
  visible: Relation[];
  camera?: Scene["camera"];
};
type Entry = { symbol: Place; layout?: Layout };

export class Bookmarks {
  private key = "";
  private entries = new Map<number, Entry>();

  load(generation: string) {
    this.key = "callmap.saved." + generation;
    this.entries.clear();
    try {
      const saved: Entry[] = JSON.parse(localStorage.getItem(this.key) ?? "[]");
      for (const item of saved) this.entries.set(item.symbol.id, item);
    } catch {
      this.entries.clear();
    }
  }

  private write() {
    try {
      localStorage.setItem(this.key, JSON.stringify([...this.entries.values()]));
    } catch {
      return false;
    }
    return true;
  }

  list() {
    return [...this.entries.values()].map((entry) => entry.symbol).reverse();
  }

  has(id: number) {
    return this.entries.has(id);
  }

  toggle(sym: Sym) {
    const { id, name, kind, path, line, parent } = sym;
    if (!this.entries.delete(id)) this.entries.set(id, { symbol: { id, name, kind, path, line, parent } });
    return this.write();
  }

  remember(sym: Sym, scene: Scene) {
    const item = this.entries.get(sym.id);
    if (!item || item.symbol.name !== sym.name || item.symbol.path !== sym.path) return;
    item.layout = {
      expanded: [...scene.expanded],
      moved: [...scene.moved],
      visible: [...scene.visible],
      camera: scene.camera,
    };
    this.write();
  }

  recall(sym: Sym): Scene | undefined {
    const saved = this.entries.get(sym.id);
    if (!saved?.layout || saved.symbol.name !== sym.name || saved.symbol.path !== sym.path) return;
    try {
      const { expanded, moved, visible, camera } = saved.layout;
      return { expanded: new Map(expanded), moved: new Map(moved), visible: new Set(visible), camera };
    } catch {
      return;
    }
  }
}
