import * as api from "./api.ts";
import { get } from "./transport.ts";
import { h } from "./dom.ts";
import { access, basename, label } from "./names.ts";
import { binding } from "./traces.ts";
import { download } from "./flow-export.ts";
import { reportPage } from "./report-page.ts";

export type Stop = {
  title: string;
  detail: string;
  file: number | null;
  line: number | null;
  path: string;
  proof: boolean;
  excerpt?: { start: number; lines: string[] };
};

function location(path?: string) {
  if (!path) return "External";
  const local = path.replaceAll("\\", "/");
  return /^(?:[a-z]:|\/)|(?:^|\/)\.\.(?:\/|$)/i.test(local) ? basename(local) : local;
}

export function itinerary(hops: api.Hop[]) {
  const stops: Stop[] = [];
  hops.forEach((hop, i) => {
    const next = hops[i + 1]?.sym;
    const target = next && label(next, true);
    const detail = !target ? "End of path"
      : hop.via ? binding(hop) + " → " + target
      : hop.access ? (access(hop.access) || "uses") + " " + target
      : "calls " + target;
    stops.push({
      title: label(hop.sym, true), detail,
      file: hop.file, line: hop.line, path: location(hop.path), proof: false,
    });
    for (const e of hop.evidence ?? []) {
      stops.push({
        title: label(e.slot, true), detail: "assigned " + label(e.value, true),
        file: e.file, line: e.line, path: location(e.path), proof: true,
      });
    }
  });
  return stops;
}

export async function collectExcerpts(
  stops: Stop[],
  read: (id: number) => Promise<Pick<api.FileView, "text" | "stale">>,
) {
  const files = new Map<number, Stop[]>();
  for (const stop of stops) {
    if (stop.file == null || !stop.line) continue;
    const group = files.get(stop.file) ?? [];
    group.push(stop);
    files.set(stop.file, group);
  }
  for (const [id, group] of files) {
    const source = await read(id);
    if (source.stale) throw new Error("Source changed");
    const lines = source.text.split(/\r?\n/);
    for (const stop of group) {
      const at = stop.line!;
      if (at < 1 || at > lines.length) throw new Error("Line outside source");
      const start = Math.max(1, at - 6);
      const snippet = lines.slice(start - 1, at + 6).map((line) =>
        line.length > 512 ? line.slice(0, 512) + "…" : line,
      );
      stop.excerpt = { start, lines: snippet };
    }
  }
}

export function exportPath(hops: api.Hop[], name: string, host: HTMLElement) {
  const include = h("input", { type: "checkbox" });
  const save = h("button", { class: "primary" }, "Download HTML");
  const cancel = h("button", { class: "add-stop" }, "Cancel");
  const message = h("p", { role: "alert", hidden: true });
  const dialog = h("dialog", { class: "export-path", "aria-labelledby": "export-title" },
    h("h2", { id: "export-title" }, "Export an interactive path"),
    h("p", null, "One offline HTML file with symbol names, file paths, line numbers and callback assignments."),
    h("label", null, include, "Include source excerpts"),
    h("p", null, "Adds up to six lines before and after each location. Check for private code before sharing."),
    message, h("div", null, cancel, save),
  );
  document.body.append(dialog);
  cancel.onclick = () => dialog.close();
  dialog.onclose = () => dialog.remove();
  save.onclick = async () => {
    message.hidden = true;
    save.disabled = include.disabled = true;
    save.textContent = "Preparing…";
    try {
      const stops = itinerary(hops);
      if (include.checked) {
        const before = await api.status();
        await collectExcerpts(stops, (id) => {
          if (!dialog.open || !host.isConnected) throw new Error("Path closed");
          return get<api.FileView>("file?id=" + id);
        });
        const after = await api.status();
        if (before.generation !== after.generation || before.revision !== after.revision)
          throw new Error("Index changed");
      }
      if (!dialog.open) return;
      if (!host.isConnected) throw new Error("Path changed");
      const page = reportPage(stops, hops.some((hop) => hop.via));
      download(new Blob([page], { type: "text/html;charset=utf-8" }), name + ".html");
      dialog.close();
    } catch {
      message.textContent = !host.isConnected
        ? "The path changed. Close this window and export the new path."
        : "Could not read current source. Refresh the index or export without excerpts.";
      message.hidden = false;
      save.textContent = "Download HTML";
      save.disabled = !host.isConnected;
      include.disabled = false;
    }
  };
  dialog.showModal();
}
