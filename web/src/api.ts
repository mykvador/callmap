import { get } from "./transport.ts";
export { NotFound } from "./transport.ts";

export type Kind =
  | "file"
  | "function"
  | "struct"
  | "union"
  | "enum"
  | "enumerator"
  | "field"
  | "typedef"
  | "global"
  | "macro"
  | "param"
  | "local";

export type Sym = {
  id: number;
  name: string;
  kind: Kind;
  parent?: string;
  file?: number;
  path?: string;
  line?: number;
  type?: string;
  static?: boolean;
  external?: boolean;
};

export type Item = {
  sym: Sym;
  n: number;
  roles: number;
  via?: Sym;
  children?: Item[];
  more?: number;
};

export type Group = {
  key: string;
  title: string;
  items: Item[];
  more?: number;
};

export type Neighborhood = {
  symbol: Sym;
  members: Item[];
  incoming: Group[];
  outgoing: Group[];
};

export type Hit = {
  id: number;
  name: string;
  kind: Kind;
  parent?: string;
  path?: string;
  line?: number;
};

export type Site = {
  file: number;
  path: string;
  line: number;
  roles: number;
  start: number;
  len: number;
  text: string;
};

export type FileView = {
  id: number;
  symbol: number | null;
  path: string;
  text: string;
  stale: boolean;
  refs: number[];
  symbols: Record<string, [string, Kind]>;
};

export type Ranked = {
  id: number;
  name: string;
  kind: Kind;
  path?: string;
  n: number;
};

export type Overview = {
  root: string;
  name: string | null;
  counts: Partial<Record<Kind, number>>;
  units: number;
  broken: number;
  entry: Ranked[];
  called: Ranked[];
  types: Ranked[];
  examples: Hop[][];
};

export type Caller = {
  sym: Sym;
  depth: number;
  next: number;
  site?: { file: number; line: number; roles: number };
  possible: boolean;
  roles: number;
};

export type Impact = {
  symbol: Sym;
  depth: number;
  files: number;
  total: number;
  immediate: number;
  possible: number;
  levels: number[];
  limited: boolean;
  matches: number;
  rows: Caller[];
};

export type TreeEntry = [number, number, string];

export type Assignment = {
  slot: Sym;
  value: Sym;
  file: number;
  line: number;
  path: string;
};

export type Hop = {
  sym: Sym;
  via: Sym | null;
  line: number | null;
  file: number | null;
  path?: string;
  receiver?: Sym;
  element?: number;
  access?: number;
  evidence?: Assignment[];
  bindings?: {
    at: number;
    via?: Sym;
    element?: number;
    file: number;
    line: number;
    path: string;
    receiver?: Sym;
    evidence: Assignment[];
  }[];
  more_bindings?: boolean;
};
export const trace = (from: number, to: number, indirect: boolean): Promise<Hop[]> =>
  get("path?from=" + from + "&to=" + to + "&indirect=" + Number(indirect));
export const revision = (since: number): Promise<number | null> => get("revision?since=" + since);
export const role = {
  DEF: 1,
  DECL: 2,
  CALL: 4,
  READ: 8,
  WRITE: 16,
  ADDR: 32,
};

class Recent<T> {
  size: number;
  map: Map<number, Promise<T>>;

  constructor(size: number) {
    this.size = size;
    this.map = new Map();
  }

  get(key: number, load: () => Promise<T>) {
    let hit = this.map.get(key);
    if (hit) {
      this.map.delete(key);
    } else {
      hit = load();
      hit.catch(() => this.map.delete(key));
    }
    this.map.set(key, hit);
    if (this.map.size > this.size) {
      const oldest = this.map.keys().next().value;
      if (oldest !== undefined) this.map.delete(oldest);
    }
    return hit;
  }
}
const symbols: Recent<Neighborhood> = new Recent(64);
const files: Recent<FileView> = new Recent(12);
export const symbol = (id: number): Promise<Neighborhood> => symbols.get(id, () => get(`symbol?id=${id}`));
export const file = (id: number): Promise<FileView> => files.get(id, () => get(`file?id=${id}`));
export const search = (q: string, kind: string = ""): Promise<Hit[]> =>
  get(`search?q=${encodeURIComponent(q)}&limit=40&kind=${kind}`);
export const frameCandidates = (names: string[]): Promise<Hit[]> =>
  get("frames?names=" + names.join(","));
export const brief = (id: number): Promise<Sym> => get("brief?id=" + id);
export const routes = (
  from: number,
  to: number,
  pointers: boolean,
  avoid: number[],
  access: string,
  via: number[],
  exact = false,
  limit = 5,
): Promise<{ routes: Hop[][]; limited: boolean; mismatch?: { at: number; from: string; to: string } }> =>
  get(
    `paths?from=${from}&to=${to}&indirect=${Number(pointers)}&limit=${limit}&access=${access}&avoid=${avoid.join(",")}&via=${via.join(",")}&exact=${Number(exact)}`,
  );
export const impact = (
  id: number,
  depth: number,
  pointers: boolean,
  q: string,
  offset: number,
  access: string,
): Promise<Impact> =>
  get(
    `impact?access=${access}&id=${id}&depth=${depth}&indirect=${Number(pointers)}&q=${encodeURIComponent(q)}&offset=${offset}`,
  );
export const sites = (
  src: number,
  dst: number,
  holds: boolean,
  target?: number,
  mask?: number,
): Promise<Site[]> =>
  get(
    `sites?src=${src}&dst=${dst}${holds ? "&holds" : ""}${target ? "&target=" + target : ""}${mask ? "&mask=" + mask : ""}`,
  );
export const tree = (): Promise<TreeEntry[]> => get("tree");
export const overview = (): Promise<Overview> => get("overview");

export type Status = {
  name: string;
  target?: string | null;
  generation: string;
  units: number;
  broken: number;
  revision: number | null;
};

export function status() {
  return get<Status>("status");
}

export function invalidate() {
  symbols.map.clear();
  files.map.clear();
}
