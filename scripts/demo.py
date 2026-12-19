import argparse
import base64
import json
import re
import shutil
import sqlite3
import subprocess
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WEB = ROOT / "web"


def snapshot(binary, project):
    process = subprocess.Popen(
        [binary, "open", project, "--no-browser", "--port", "17321"],
        stderr=subprocess.PIPE, text=True,
    )
    try:
        for line in process.stderr:
            if line.startswith("serving on "):
                url = line.split()[2].rstrip(",") + "api/"
                break
        else:
            raise RuntimeError("Could not start callmap")

        def get(path):
            with urllib.request.urlopen(url + path, timeout=10) as res:
                return json.load(res)

        data = {"revision": None, "tree": get("tree"), "overview": get("overview")}
        data["status"] = get("status")
        data["status"]["generation"] = "devices-example"
        data["diagnostics?offset=0&q="] = get("diagnostics")
        data["overview"]["root"] = "tests/fixtures/devices"
        for file, _, _ in data["tree"]:
            key = f"file?id={file}"
            data[key] = get(key)
        db = sqlite3.connect(project / ".callmap/index.db")
        functions = {}
        for sid, name, kind in db.execute("SELECT id,name,kind FROM symbols ORDER BY id"):
            key = f"symbol?id={sid}"
            data[key] = get(key)
            if kind == 1:
                functions[name] = sid
            if kind not in (1, 6, 8):
                continue
            modes = ("any",) if kind == 1 else ("any", "read", "read-only", "write", "update", "address")
            for indirect in (0, 1):
                for access in modes:
                    opts = f"indirect={indirect}&access={access}"
                    impact = get(f"impact?id={sid}&{opts}&depth=12")
                    data[f"impact:{sid}:{indirect}:{access}"] = impact
                    sources = [row["sym"]["id"] for row in impact["rows"]]
                    if kind == 1:
                        sources.append(sid)
                    for source in sources:
                        key = f"paths?from={source}&to={sid}&{opts}&limit=5"
                        data[key] = get(key)
        for a, b, kind in db.execute("""
            SELECT src,dst,kind FROM edges UNION
            SELECT e.src,s.parent,4 FROM edges e JOIN symbols s ON e.dst=s.id
            WHERE s.parent IS NOT NULL
        """):
            key = f"sites?src={a}&dst={b}" + ("&holds" if kind == 3 else "")
            data[key] = get(key)
        for caller, slot in db.execute("SELECT src,dst FROM edges WHERE kind=2"):
            for target in functions.values():
                key = f"sites?src={caller}&dst={slot}&target={target}"
                sites = get(key)
                if sites:
                    data[key] = sites
        db.close()
        modules = {}
        for source in (WEB / "src").glob("*.ts"):
            name = source.stem + ".js"
            with urllib.request.urlopen(url[:-4] + "js/" + name, timeout=10) as response:
                modules[name] = response.read().decode("utf8")
        return data, modules, "#/path/{}/{}/1".format(functions["main"], functions["on_event"])
    finally:
        process.terminate()
        process.wait()


def inline(mime, raw):
    return "data:" + mime + ";base64," + base64.b64encode(raw).decode()


def bundle(data, scripts, route):
    html = (WEB / "index.html").read_text(encoding="utf8")
    links = re.findall(r'<link rel="stylesheet" href="([\w.-]+\.css)">', html)
    css = "\n".join((WEB / sheet).read_text(encoding="utf8") for sheet in links)
    for sheet in links[1:]:
        html = html.replace(f'<link rel="stylesheet" href="{sheet}">', "")
    for font in (WEB / "fonts").glob("*.woff2"):
        css = css.replace("fonts/" + font.name, inline("font/woff2", font.read_bytes()))
    css += "\n/* " + (WEB / "fonts/OFL.txt").read_text(encoding="utf8") + " */"
    html = re.sub(r'<link rel="preload".*\n', "", html)
    html = html.replace("icon.svg", inline("image/svg+xml", (WEB/"icon.svg").read_bytes()))
    html = html.replace('<link rel="stylesheet" href="style.css">', "<style>" + css + "</style>")
    modules = {}
    for name, js in scripts.items():
        if name == "transport.js":
            adapter = (ROOT / "scripts/offline.js").read_text(encoding="utf8")
            js = "const snapshot=" + json.dumps(data, separators=(",", ":")) + ";\n" + adapter
        js = js.replace('from "./', 'from "demo/')
        modules["demo/" + name] = inline("text/javascript", js.encode())
    tags = '<script type="importmap">' + json.dumps({"imports": modules}) + '</script>'
    tags += '<script type="module">if (!location.hash) history.replaceState(null,"","' + route
    tags += '"); await import("demo/main.js");</script>'
    return html.replace('<script type="module" src="js/main.js"></script>', tags)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp) / "devices"
        shutil.copytree(ROOT / "tests/fixtures/devices", project, ignore=shutil.ignore_patterns(".callmap"))
        page = bundle(*snapshot(args.binary.resolve(), project))
        if str(project) in page:
            raise ValueError("Unexpected local path")
        args.output.write_text(page, encoding="utf8")
