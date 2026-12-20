import argparse
import json
import re
import shutil
import subprocess
import tempfile
import threading
from pathlib import Path

FIXTURE = Path(__file__).resolve().parents[1] / "tests/fixtures/dispatch/dispatch.c"
TARGETS = ("tick", "stop", "wake")


def run(root, *command):
    return subprocess.check_output(command, cwd=root, text=True, timeout=30)


def observed(root, cc):
    binary = root / "check.exe"
    if Path(cc).stem.lower() == "cl":
        run(root, cc, "/nologo", "/std:c11", FIXTURE.name, "/Fe:check.exe")
    else:
        run(root, cc, "-std=c11", FIXTURE.name, "-o", binary)
    paths = set()
    entries = []
    for name in run(root, binary).splitlines():
        if name in TARGETS:
            paths.add((entries[-1], name))
        else:
            entries.append(name)
    if len(entries) != len(set(entries)) or not entries:
        raise ValueError("Expected distinct entry points")
    return paths, entries


def callmap_paths(root, binary, entries):
    def query(*args):
        return json.loads(run(root, binary, *args, "--json", root))

    query("index")
    paths = set()
    for target in TARGETS:
        impact = query("impact", target, "--indirect", "--depth", "12")
        callers = {row["sym"]["name"] for row in impact["rows"]}
        for entry in entries:
            route = query("path", entry, target, "--indirect")
            if route["limited"] or impact["limited"]:
                raise RuntimeError(f"Search truncated for {entry} -> {target}")
            if bool(route["routes"]) != (entry in callers):
                raise RuntimeError(f"Path and impact disagree for {entry} -> {target}")
            if route["routes"]:
                paths.add((entry, target))
    return paths


class Protocol:
    def __init__(self, process):
        self.process = process
        self.seq = 0

    def send(self, **fields):
        data = json.dumps({"jsonrpc": "2.0", **fields}).encode()
        self.process.stdin.write(f"Content-Length: {len(data)}\r\n\r\n".encode() + data)
        self.process.stdin.flush()

    def request(self, method, **params):
        self.seq += 1
        self.send(id=self.seq, method=method, params=params)
        stream = self.process.stdout
        while True:
            headers = {}
            while True:
                line = stream.readline()
                if not line:
                    raise RuntimeError("clangd disconnected")
                if not line.strip():
                    break
                key, value = line.split(b":", 1)
                headers[key.lower()] = value.strip()
            reply = json.loads(stream.read(int(headers[b"content-length"])))
            if "method" in reply:
                if "id" in reply:
                    self.send(id=reply["id"], error={"code": -32601, "message": "Unsupported"})
                continue
            if reply.get("id") != self.seq:
                raise RuntimeError(reply)
            if "error" in reply:
                raise RuntimeError(reply["error"])
            return reply["result"]


def hierarchy(client, root):
    doc = root / FIXTURE.name
    source = doc.read_text(encoding="utf8")
    client.request("initialize", rootUri=root.as_uri(), processId=None, capabilities={
        "textDocument": {"callHierarchy": {"dynamicRegistration": False}}
    })
    client.send(method="initialized", params={})
    client.send(method="textDocument/didOpen", params={"textDocument": {
        "uri": doc.as_uri(), "text": source, "languageId": "c", "version": 1
    }})
    document = {"uri": doc.as_uri()}
    client.request("textDocument/documentSymbol", textDocument=document)
    items = {}
    for line, code in enumerate(source.splitlines()):
        match = re.match(r"static void (\w+)\(", code)
        if match:
            position = {"line": line, "character": match.start(1)}
            result = client.request("textDocument/prepareCallHierarchy",
                                    textDocument=document, position=position)
            if not result:
                raise RuntimeError(f"No hierarchy item for {match[1]}")
            items[match[1]] = result[0]
    previous = None
    for _ in range(5):
        graph = {}
        for name, item in items.items():
            calls = client.request("callHierarchy/incomingCalls", item=item)
            graph[name] = {c["from"]["name"].split("(")[0] for c in calls or []}
        if graph == previous and "direct" in graph["tick"]:
            return graph
        previous = graph
    raise RuntimeError(f"No stable call hierarchy with the direct control case: {graph}")


def clangd_paths(root, binary, entries):
    command = [binary, "--log=error", "--enable-config=false", "-j=2"]
    with subprocess.Popen(command, cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
        timeout = threading.Timer(60, process.kill)
        timeout.start()
        try:
            client = Protocol(process)
            graph = hierarchy(client, root)
            client.request("shutdown")
            client.send(method="exit", params={})
            process.wait(timeout=5)
        finally:
            timeout.cancel()
            if process.poll() is None:
                process.kill()
    paths = set()
    for target in TARGETS:
        seen = set()
        queue = [target]
        while queue:
            name = queue.pop()
            if name not in seen:
                seen.add(name)
                queue.extend(graph.get(name, ()))
        paths.update((name, target) for name in entries if name in seen)
    return paths


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("callmap", type=Path)
    parser.add_argument("--cc", default="cc")
    parser.add_argument("--clangd", default="clangd")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    clangd = shutil.which(args.clangd)
    if not clangd:
        parser.error(f"Cannot find {args.clangd}")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        shutil.copyfile(FIXTURE, root / FIXTURE.name)
        commands = [{"directory": str(root), "file": FIXTURE.name,
                     "arguments": ["clang", "-std=c11", "-c", FIXTURE.name]}]
        (root / "compile_commands.json").write_text(json.dumps(commands), encoding="utf8")
        truth, entries = observed(root, args.cc)

        def score(paths):
            return {"found": len(paths & truth), "missed": sorted(truth - paths),
                    "extra": sorted(paths - truth)}

        report = {
            "fixture": FIXTURE.name, "pairs": len(entries) * len(TARGETS),
            "observed": sorted(truth), "entries": entries, "targets": TARGETS,
            "clangd_version": run(root, clangd, "--version").splitlines()[0],
            "clangd_incoming": score(clangd_paths(root, Path(clangd).resolve(), entries)),
            "callmap_indirect": score(callmap_paths(root, args.callmap.resolve(), entries)),
        }
        result = json.dumps(report, indent=2) + "\n"
        if args.output:
            args.output.write_text(result, encoding="utf8")
        print(result)


if __name__ == "__main__":
    main()
