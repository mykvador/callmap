export class NotFound extends Error {}

export async function get(path) {
  if (path in snapshot) return snapshot[path];
  const [endpoint, params] = path.split("?");
  const q = new URLSearchParams(params);
  const id = Number(q.get("id"));
  const access = q.get("access") || "any";
  const mode = Number(q.get("indirect"));
  const query = (q.get("q") || "").trim().toLowerCase();
  if (endpoint === "brief") return snapshot["symbol?id=" + id].symbol;
  if (endpoint === "frames") {
    const names = new Set(q.get("names").split(","));
    return Object.keys(snapshot)
      .filter((key) => key.startsWith("symbol?id="))
      .map((key) => snapshot[key].symbol)
      .filter((s) => s.kind === "function" && names.has(s.name));
  }
  if (endpoint === "search") {
    const needle = query.replace(/::|->/g, ".");
    return Object.keys(snapshot)
      .filter((key) => key.startsWith("symbol?id="))
      .map((key) => snapshot[key].symbol)
      .filter((s) => s.name && !["param", "local"].includes(s.kind))
      .filter((s) =>
        q.get("kind") === "target"
          ? ["function", "field", "global"].includes(s.kind)
          : !q.get("kind") || s.kind === q.get("kind"),
      )
      .filter((s) => (s.parent ? s.parent + "." + s.name : s.name).toLowerCase().includes(needle))
      .sort((a, b) => a.name.length - b.name.length);
  }
  if (endpoint === "impact") {
    const data = snapshot["impact:" + id + ":" + mode + ":" + access];
    const depth = Number(q.get("depth"));
    const rows = data.rows.filter((r) => r.depth <= depth);
    const matches = rows.filter((r) =>
      [r.sym.name, r.sym.path].some((s) => s?.toLowerCase().includes(query)),
    );
    return {
      ...data,
      depth,
      rows: matches,
      total: rows.length,
      matches: matches.length,
      levels: data.levels.slice(0, depth),
      possible: rows.filter((r) => r.possible).length,
      files: new Set(rows.map((r) => r.sym.file).filter(Boolean)).size,
    };
  }
  if (endpoint === "paths" || endpoint === "path") {
    const key =
      "paths?from=" +
      q.get("from") +
      "&to=" +
      q.get("to") +
      "&indirect=" +
      mode +
      "&access=" +
      access +
      "&limit=10";
    const skip = new Set((q.get("avoid") || "").split(",").map(Number));
    const via = (q.get("via") || "").split(",").filter(Boolean).map(Number);
    const routes = (snapshot[key]?.routes || []).filter((path) => {
      if (q.get("exact") === "1") {
        const ids = [Number(q.get("from")), ...via, Number(q.get("to"))];
        return path.length === ids.length && path.every((hop, i) => hop.sym.id === ids[i]);
      }
      let next = 0;
      for (const hop of path) {
        if (skip.has(hop.sym.id)) return false;
        if (hop.sym.id === via[next]) next++;
      }
      return next === via.length;
    });
    if (endpoint === "path") return routes[0] || [];
    return { routes: routes.slice(0, Number(q.get("limit")) || 5), limited: false };
  }
  if (endpoint === "sites") {
    const mask = Number(q.get("mask"));
    const sites = snapshot[path.split("&mask=")[0]] || [];
    return sites.filter((site) => !mask || site.roles & mask);
  }
  throw new NotFound(path);
}
