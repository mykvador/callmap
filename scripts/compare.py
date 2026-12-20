import argparse
import json
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

from hierarchy import shortest_paths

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


def clangd_paths(root, binary, entries):
    doc = root / FIXTURE.name
    positions = {}
    for line, code in enumerate(doc.read_text(encoding="utf8").splitlines()):
        match = re.match(r"static void (\w+)\(", code)
        if match and match[1] in TARGETS:
            positions[match[1]] = doc, line, match.start(1)
    assert set(positions) == set(TARGETS)
    paths = shortest_paths(binary, root, root, [doc], positions, entries, {("direct", "tick")})
    return {(path[0], path[-1]) for path in paths}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("callmap", type=Path)
    parser.add_argument("--cc", default="cc")
    parser.add_argument("--clangd", help="also trace incoming calls with this clangd executable")
    parser.add_argument("--check", action="store_true", help="fail if Callmap misses or adds any paths")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    clangd = shutil.which(args.clangd) if args.clangd else None
    if args.clangd and not clangd:
        parser.error(f"Cannot find {args.clangd}")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        shutil.copyfile(FIXTURE, root / FIXTURE.name)
        commands = [{"directory": str(root), "file": FIXTURE.name,
                     "arguments": ["clang", "-std=c11", "-c", FIXTURE.name]}]
        (root / "compile_commands.json").write_text(json.dumps(commands), encoding="utf8")
        truth, entries = observed(root, args.cc)

        pairs = len(entries) * len(TARGETS)

        def score(paths):
            return {
                "found": len(paths & truth),
                "correct_rejections": pairs - len(paths | truth),
                "missed": sorted(truth - paths),
                "extra": sorted(paths - truth),
            }

        actual = callmap_paths(root, args.callmap.resolve(), entries)
        report = {
            "fixture": FIXTURE.name, "pairs": pairs,
            "observed": sorted(truth), "entries": entries, "targets": TARGETS,
            "callmap_indirect": score(actual),
        }
        if clangd:
            clangd = Path(clangd).resolve()
            report["clangd_version"] = run(root, clangd, "--version").splitlines()[0]
            report["clangd_incoming"] = score(clangd_paths(root, clangd, entries))
        result = json.dumps(report, indent=2) + "\n"
        if args.output:
            args.output.write_text(result, encoding="utf8")
        print(result)
        if args.check and actual != truth:
            raise SystemExit("Callmap results differ from the fixture trace")


if __name__ == "__main__":
    main()
