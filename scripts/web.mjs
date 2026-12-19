import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { join } from "node:path";

const [src, dest] = process.argv.slice(2);
mkdirSync(dest, { recursive: true });
for (const name of readdirSync(src).sort()) {
  if (!name.endsWith(".ts")) continue;
  const code = readFileSync(join(src, name), "utf8");
  const js = stripTypeScriptTypes(code, { mode: "transform" })
    .replace(/from "(\.\/[\w-]+)\.ts"/g, 'from "$1.js"');
  writeFileSync(join(dest, name.replace(/\.ts$/, ".js")), js);
}
