// @ts-check

/**
 * @typedef {"file" | "function" | "struct" | "union" | "enum" | "enumerator" | "field"
 *   | "typedef" | "global" | "macro" | "param" | "local"} Kind
 *
 * @typedef {{
 *   id: number, name: string, kind: Kind, parent?: string, file?: number,
 *   path?: string, line?: number, type?: string, static?: boolean, external?: boolean
 * }} Sym
 *
 * @typedef {{ sym: Sym, n: number, roles: number, via?: Sym, children?: Item[], more?: number }} Item
 * @typedef {{ key: string, title: string, items: Item[], more?: number }} Group
 * @typedef {{ symbol: Sym, members: Item[], incoming: Group[], outgoing: Group[] }} Neighborhood
 * @typedef {{ id: number, name: string, kind: Kind, parent?: string, path?: string, line?: number }} Hit
 * @typedef {{ file: number, path: string, line: number, roles: number, start: number, len: number, text: string }} Site
 *
 * @typedef {{
 *   id: number, symbol: number | null, path: string, text: string, stale: boolean,
 *   refs: number[], symbols: Record<string, [string, Kind]>
 * }} FileView
 *
 * @typedef {{ id: number, name: string, kind: Kind, path?: string, n: number }} Ranked
 * @typedef {{
 *   root: string, name: string | null, counts: Partial<Record<Kind, number>>, units: number,
 *   broken: number, entry: Ranked[], called: Ranked[], types: Ranked[]
 * }} Overview
 *
 * @typedef {{ sym: Sym, depth: number, next: number, possible: boolean, roles: number }} Caller
 * @typedef {{ symbol: Sym, depth: number, files: number, total: number, immediate: number,
 *   possible: number, levels: number[], limited: boolean, matches: number, rows: Caller[] }} Impact
 * @typedef {[number, number, string]} TreeEntry file id, file symbol id, path
 */

/** @typedef {{ slot: Sym, value: Sym, file: number, line: number, path: string }} Assignment */
/** @typedef {{ sym: Sym, via: Sym|null, line: number|null, file: number|null, path?: string, receiver?: Sym, evidence?: Assignment[] }} Hop */

/** @param {number} from @param {number} to @param {boolean} indirect @returns {Promise<Hop[]>} */
export const trace = (from, to, indirect) => get('path?from='+from+'&to='+to+'&indirect='+Number(indirect));

/** @returns {Promise<number|null>} */
export const revision = () => get("revision");

export const role = {
  DEF: 1,
  DECL: 2,
  CALL: 4,
  READ: 8,
  WRITE: 16,
  ADDR: 32,
};

export class NotFound extends Error {}

/**
 * @template T
 * @param {string} path
 * @returns {Promise<T>}
 */
async function get(path) {
  const res = await fetch(`api/${path}`);
  if (res.status === 404) throw new NotFound(path);
  if (!res.ok) throw new Error(`${res.status} ${await res.text()}`);
  return res.json();
}

/**
 * Small most-recently-used cache, so moving back along the trail is instant.
 * @template T
 */
class Recent {
  /** @param {number} size */
  constructor(size) {
    this.size = size;
    /** @type {Map<number, Promise<T>>} */
    this.map = new Map();
  }

  /**
   * @param {number} key
   * @param {() => Promise<T>} load
   */
  get(key, load) {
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

/** @type {Recent<Neighborhood>} */
const symbols = new Recent(64);
/** @type {Recent<FileView>} */
const files = new Recent(12);

/** @param {number} id @returns {Promise<Neighborhood>} */
export const symbol = (id) => symbols.get(id, () => get(`symbol?id=${id}`));

/** @param {number} id @returns {Promise<FileView>} */
export const file = (id) => files.get(id, () => get(`file?id=${id}`));

/** @param {string} q @param {string} [kind] @returns {Promise<Hit[]>} */
export const search = (q,kind="") => get(`search?q=${encodeURIComponent(q)}&limit=40&kind=${kind}`);

/** @param {number} id @returns {Promise<Sym>} */
export const brief = (id) => get("brief?id="+id);

/** @param {number} from @param {number} to @param {boolean} pointers @param {number[]} avoid
 * @returns {Promise<{routes:Hop[][],limited:boolean}>} */
export const routes = (from,to,pointers,avoid) =>
  get(`paths?from=${from}&to=${to}&indirect=${Number(pointers)}&limit=5&avoid=${avoid.join(",")}`);

/** @param {number} id @param {number} depth @param {boolean} pointers @param {string} q @param {number} offset
 * @returns {Promise<Impact>} */
export const impact = (id,depth,pointers,q,offset) =>
  get(`impact?id=${id}&depth=${depth}&indirect=${Number(pointers)}&q=${encodeURIComponent(q)}&offset=${offset}`);

/**
 * @param {number} src
 * @param {number} dst
 * @param {boolean} holds
 * @param {number} [target]
 * @returns {Promise<Site[]>}
 */
export const sites = (src, dst, holds, target) => get(`sites?src=${src}&dst=${dst}${holds ? "&holds" : ""}${target ? "&target="+target : ""}`);

/** @returns {Promise<TreeEntry[]>} */
export const tree = () => get("tree");

/** @returns {Promise<Overview>} */
export const overview = () => get("overview");
