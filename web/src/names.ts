import type { Kind } from "./api.ts";
const KIND: Record<Kind, string> = {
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
export const kindName = (kind: Kind) => KIND[kind] ?? kind;

export function label(s: { name: string; kind: Kind; parent?: string }, qualified: boolean = false) {
  if (!s.name) return `(anonymous ${kindName(s.kind)})`;
  if (qualified && s.parent && (s.kind === "field" || s.kind === "enumerator")) {
    return `${s.parent}.${s.name}`;
  }
  return s.name;
}
export const basename = (path: string | undefined) => (path ? path.slice(path.lastIndexOf("/") + 1) : "");
const join = (type: string, name: string) => (type.endsWith("*") ? type + name : `${type} ${name}`);

function declare(type: string, name: string) {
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

export function signature(s: { name: string; kind: Kind; type?: string }) {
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

export function access(roles: number) {
  const out = [];
  if (roles & 8) out.push("reads");
  if (roles & 16) out.push("writes");
  if (roles & 32) out.push("takes address");
  return out.join(", ");
}
