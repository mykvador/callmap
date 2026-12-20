import json
import subprocess
import threading
from collections import deque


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
                if reply["method"] == "textDocument/publishDiagnostics":
                    errors = [d for d in reply["params"]["diagnostics"] if d.get("severity") == 1]
                    if errors:
                        raise RuntimeError(errors)
                if "id" in reply:
                    self.send(id=reply["id"], error={"code": -32601, "message": "Unsupported"})
                continue
            if reply.get("id") != self.seq:
                raise RuntimeError(reply)
            if "error" in reply:
                raise RuntimeError(reply["error"])
            return reply["result"]


def incoming_paths(client, targets, entries):
    graph = {}
    result = set()
    for target, item in targets.items():
        queue = deque([(item, (target,))])
        best = {}
        while queue:
            node, path = queue.popleft()
            pos = node["selectionRange"]["start"]
            key = node["uri"], pos["line"], pos["character"]
            if len(path) > best.setdefault(key, len(path)):
                continue
            if path[0] in entries:
                result.add(path)
            if key not in graph:
                calls = client.request("callHierarchy/incomingCalls", item=node)
                graph[key] = [row["from"] for row in calls or []]
            for caller in graph[key]:
                name = caller["name"].split("(")[0]
                queue.append((caller, (name, *path)))
    return result


def hierarchy(client, root, sources, positions, entries, controls):
    client.request("initialize", rootUri=root.as_uri(), processId=None, capabilities={
        "textDocument": {"callHierarchy": {"dynamicRegistration": False}}
    })
    client.send(method="initialized", params={})
    for doc in sources:
        client.send(method="textDocument/didOpen", params={"textDocument": {
            "uri": doc.as_uri(), "text": doc.read_text(encoding="utf8"), "languageId": "c", "version": 1
        }})
    for doc in sources:
        client.request("textDocument/documentSymbol", textDocument={"uri": doc.as_uri()})
    items = {}
    for name, (doc, line, column) in positions.items():
        result = client.request("textDocument/prepareCallHierarchy", textDocument={"uri": doc.as_uri()},
                                position={"line": line, "character": column})
        if not result or result[0]["name"].split("(")[0] != name:
            raise RuntimeError(f"No hierarchy item for {name}")
        items[name] = result[0]
    previous = None
    for _ in range(6):
        paths = incoming_paths(client, items, entries)
        if paths == previous and controls <= paths:
            return paths
        previous = paths
    raise RuntimeError(f"Unstable call hierarchy or missing direct control paths: {previous}")


def shortest_paths(binary, root, database, sources, positions, entries, controls):
    command = [binary, "--log=error", "--enable-config=false", "-j=4",
               "--compile-commands-dir=" + str(database)]
    with subprocess.Popen(command, cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
        timeout = threading.Timer(90, process.kill)
        timeout.start()
        try:
            client = Protocol(process)
            paths = hierarchy(client, root, sources, positions, entries, controls)
            client.request("shutdown")
            client.send(method="exit", params={})
            process.wait(timeout=5)
            return paths
        finally:
            timeout.cancel()
            if process.poll() is None:
                process.kill()
