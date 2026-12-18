// @ts-check

/** @typedef {import("./api.js").Kind} Kind */

/** @type {Record<Kind, string>} */
const KIND = {
  file: "file",
  function: "function",
  struct: "struct",
  union: "union",
  enum: "enum",
  enumerator: "enum constant",
  field: "field",
  typedef: "typedef",
  global: "global",
  macro: "macro",
  param: "parameter",
  local: "local variable",
};

/** @param {Kind} kind */
export const kindName = (kind) => KIND[kind] ?? kind;

/**
 * What to call a symbol on screen. Anonymous structs and enums have no name
 * of their own, and a field means little without its struct.
 * @param {{ name: string, kind: Kind, parent?: string }} s
 * @param {boolean} [qualified]
 */
export function label(s, qualified = false) {
  if (!s.name) return `(anonymous ${kindName(s.kind)})`;
  if (qualified && s.parent && (s.kind === "field" || s.kind === "enumerator")) {
    return `${s.parent}.${s.name}`;
  }
  return s.name;
}

/** @param {string | undefined} path */
export const basename = (path) => (path ? path.slice(path.lastIndexOf("/") + 1) : "");

/**
 * @param {string} type
 * @param {string} name
 */
const join = (type, name) => (type.endsWith("*") ? type + name : `${type} ${name}`);

/**
 * Puts a name where C wants it: inside the parentheses of a pointer to a
 * function or array, before the brackets of an array, or after the type.
 * @param {string} type
 * @param {string} name
 */
function declare(type, name) {
  const paren = type.indexOf("(*");
  if (paren >= 0) {
    let j = paren + 1;
    while (type[j] === "*" || type[j] === " ") j++;
    return type.slice(0, j) + name + type.slice(j);
  }
  const bracket = type.indexOf("[");
  if (bracket >= 0) return join(type.slice(0, bracket).trimEnd(), name) + type.slice(bracket);
  return join(type, name);
}

/**
 * A declaration as it would be written: `int fileread(struct file *, uint64, int)`.
 * @param {{ name: string, kind: Kind, type?: string }} s
 */
export function signature(s) {
  const t = s.type;
  if (!t) return "";
  switch (s.kind) {
    case "function": {
      const open = t.indexOf("(");
      if (open < 0) return join(t, s.name);
      if (t[open + 1] === "*") return declare(t, s.name);
      return join(t.slice(0, open).trimEnd(), s.name) + t.slice(open);
    }
    case "field":
    case "global":
    case "param":
    case "local":
      return declare(t, s.name);
    case "typedef":
      return `typedef ${declare(t, s.name)}`;
    default:
      return "";
  }
}

/** @param {number} roles */
export function access(roles) {
  const out = [];
  if (roles & 8) out.push("reads");
  if (roles & 16) out.push("writes");
  if (roles & 32) out.push("takes address");
  return out.join(", ");
}
