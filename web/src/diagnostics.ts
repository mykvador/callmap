import { get } from "./transport.ts";
import { h } from "./dom.ts";
import { icon, tool } from "./icons.ts";

type Problem = {
  unit: string;
  message: string;
  errors: number;
  path: string;
  line: number | null;
  file: number | null;
};

type Report = {
  clang: string;
  compdb: string | null;
  units: number;
  broken: number;
  errors: number;
  failed: number;
  matches: number;
  problems: Problem[];
};

function guidance(problem: Problem) {
  if (problem.message.includes("file not found")) return "Check the include path or generate the missing header.";
  if (problem.message.includes("unknown type name"))
    return "Check the selected build configuration and included headers.";
  if (problem.message.includes("asm")) return "Check the target architecture and compiler dialect.";
  if (problem.message.includes("libclang error"))
    return "Check that the input still exists and the command matches the compiler.";
  return "";
}

export function diagnostics(open: (file: number, line: number) => void) {
  const heading = h("div", { class: "report-summary" });
  const items = h("div", { class: "problems" });
  const status = h("span", { role: "status" });
  const more = h("button", { class: "secondary", hidden: true }, "Show more");
  const filter = h("input", {
    type: "search",
    placeholder: "Filter by file or error",
    "aria-label": "Filter diagnostics",
  });
  const form = h("div", { class: "filter-bar" }, filter, status);
  const root = h(
    "article",
    { class: "diagnostics impact" },
    h("p", { class: "eyebrow" }, "Project index"),
    h("h1", null, "Compiler diagnostics"),
    heading,
    form,
    items,
    more,
  );
  let version = 0;
  let offset = 0;

  function row(p: Problem) {
    const source = p.line ? `${p.path}:${p.line}` : p.path;
    const at =
      p.file == null
        ? h("span", { class: "place" }, source)
        : h(
            "button",
            { class: "place", title: "Open source", onclick: () => open(p.file!, p.line ?? 1) },
            icon("file", 14),
            source,
          );
    const help = guidance(p);
    return h(
      "section",
      { class: "problem" },
      h("div", null, at, p.path !== p.unit ? h("small", null, "in ", p.unit) : null),
      h("p", null, p.message),
      help ? h("small", null, help) : null,
      p.errors > 1 ? h("small", null, `First of ${p.errors} errors`) : null,
    );
  }

  function summary(r: Report) {
    const clean = r.units - r.broken;
    heading.replaceChildren(
      h("p", { class: "compiler" }, r.clang.split(" (")[0], " · ", r.compdb ?? "Guessed include paths"),
      h(
        "div",
        { class: "metrics" },
        [
          ["Clean units", clean],
          ["With errors", r.broken],
          ["Failed to parse", r.failed],
          ["Errors", r.errors],
        ].map(([title, value]) => h("div", null, h("strong", null, value), h("span", null, title))),
      ),
      h(
        "p",
        { class: "advice" },
        r.broken
          ? "Calls and field uses can be missing in these units. The first error for each unit is shown below."
          : "Clang reported no errors in the indexed translation units.",
      ),
      r.compdb
        ? ""
        : h("p", { class: "advice" }, "For more accurate results, export compile_commands.json from your build."),
    );
    form.hidden = !r.broken;
  }

  async function load(append = false) {
    const n = ++version;
    more.hidden = true;
    if (!append) offset = 0;
    status.textContent = "Loading…";
    try {
      const report = await get<Report>(`diagnostics?offset=${offset}&q=${encodeURIComponent(filter.value)}`);
      if (version !== n) return;
      if (!append) {
        summary(report);
        items.replaceChildren();
      }
      items.append(...report.problems.map(row));
      offset += report.problems.length;
      status.textContent = `${offset} of ${report.matches}`;
      more.hidden = offset >= report.matches;
    } catch {
      if (version !== n) return;
      items.replaceChildren(tool("reset", "Retry loading diagnostics", () => load(), "Retry"));
      status.textContent = "Could not read the index";
    }
  }
  root.addEventListener("indexchange", (event) => {
    event.preventDefault();
    load();
  });
  filter.oninput = () => load();
  more.onclick = () => load(true);
  load();
  return root;
}
