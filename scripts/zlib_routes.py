import argparse
import hashlib
import json
import re
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

from hierarchy import shortest_paths

SHA256 = "02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584"
ENTRIES = ["cover_support", "cover_wrap", "cover_back", "cover_inflate", "cover_trees", "cover_fast"]
FILES = {
    "test/infcover.c": ["mem_alloc", "mem_free", "pull", "push"],
    "inflate.c": ["inflate"],
    "infback.c": ["inflateBack"],
    "inffast.c": ["inflate_fast"],
    "inftrees.c": ["inflate_table"],
}
TARGETS = [name for names in FILES.values() for name in names]
FLAGS = ["-G", "Ninja", "-DCMAKE_BUILD_TYPE=Debug", "-DZLIB_BUILD_TESTING=OFF", "-DZLIB_BUILD_SHARED=OFF"]
CONTROLS = {
    ("cover_trees", "inflate_table"),
    ("cover_back", "inflateBack"),
    ("cover_fast", "inf", "inflate"),
}


def run(root, *args):
    return subprocess.check_output(args, cwd=root, timeout=90)


def prepare(root, traced):
    with (root / "CMakeLists.txt").open("a") as f:
        f.write("\nadd_executable(callmap_check test/infcover.c)\n")
        f.write("target_link_libraries(callmap_check PRIVATE ZLIB::ZLIBSTATIC)\n")
    shutil.copytree(root, traced)
    shutil.copy(Path(__file__).resolve().parents[1] / "tests/stack_capture.c", traced)
    with (traced / "CMakeLists.txt").open("a") as f:
        f.write("target_sources(callmap_check PRIVATE stack_capture.c)\n")
        f.write("target_link_libraries(callmap_check PRIVATE dbghelp)\n")
    positions = {}
    for file, names in FILES.items():
        original = (root / file).read_text(encoding="utf8")
        code = original
        for name in names:
            definition = re.compile(r"^\w[^;{}()\n]*\b(" + name + r")\s*\([^;{}]*\)\s*\{", re.M)
            match, = definition.finditer(original)
            before = original[:match.start(1)]
            positions[name] = root / file, before.count("\n"), len(before.rsplit("\n", 1)[-1])
            probe = " { extern void trace_stack(void); trace_stack(); }"
            code = definition.sub(lambda m: m[0] + probe, code)
        (traced / file).write_text(code, encoding="utf8", newline="\n")
    return positions


def observed(root):
    run(root, "cmake", "-B", "build", *FLAGS)
    run(root, "cmake", "--build", "build", "--target", "callmap_check")
    exe = root / "build/callmap_check.exe"
    result = subprocess.run([exe], cwd=exe.parent, capture_output=True, check=True, timeout=30)
    stack = []
    paths = set()
    for row in result.stderr.splitlines():
        if not row.startswith(b"frame\t"):
            continue
        name = row.decode("ascii").split("\t")[1]
        if name == "main":
            assert stack[-1] in ENTRIES and stack[0] in TARGETS, stack
            paths.add(tuple(reversed(stack)))
            stack.clear()
        else:
            stack.append(name)
    assert not stack and CONTROLS <= paths
    assert {path[0] for path in paths} == set(ENTRIES)
    assert {path[-1] for path in paths} == set(TARGETS)
    return paths


def callmap_paths(binary, root, stacks):
    def query(*args):
        return json.loads(run(root, binary, *args, "--json", "."))

    run(root, binary, "compdb", ".", "--run", "--", *FLAGS)
    index = query("index", "--target", "callmap_check")
    assert index["units"] == 16 and not index["broken"] and not index["failed"], index
    first = set()
    shortest = set()
    for target in TARGETS:
        impact = query("impact", target, "--indirect", "--depth", "12")
        assert not impact["limited"] and impact["total"] == len(impact["rows"])
        callers = {row["sym"]["name"] for row in impact["rows"]}
        for entry in ENTRIES:
            data = query("path", entry, target, "--indirect", "--limit", "5")
            assert not data["limited"]
            paths = [tuple(h["sym"]["name"] for h in route) for route in data["routes"]]
            assert bool(paths) == (entry in callers), (entry, target)
            if paths:
                first.add(paths[0])
                shortest.update(p for p in paths if len(p) == len(paths[0]))
    matched = set()
    for stack in sorted(stacks):
        via = [arg for fn in stack[1:-1] for arg in ("--via", fn)]
        result = query("path", stack[0], stack[-1], "--indirect", "--exact", *via)
        assert not result["limited"]
        if result["routes"]:
            assert len(result["routes"]) == 1
            assert tuple(h["sym"]["name"] for h in result["routes"][0]) == stack
            matched.add(stack)
    return first, shortest, matched


def endpoints(paths):
    return {(p[0], p[-1]) for p in paths}


def score(paths, stacks):
    pairs = endpoints(paths)
    observed_pairs = endpoints(stacks)
    exact = endpoints(paths & stacks)
    return {
        "observed_pairs_found": len(pairs & observed_pairs),
        "missed": sorted(observed_pairs - pairs),
        "unobserved": sorted(pairs - observed_pairs),
        "pairs_with_matching_stack": len(exact),
        "without_matching_stack": sorted(observed_pairs - exact),
        "routes": sorted(paths),
    }


def compare(binary, clangd, root):
    traced = root.parent / "traced"
    positions = prepare(root, traced)
    stacks = observed(traced)
    first, shortest, matched = callmap_paths(binary, root, stacks)
    report = {
        "source": "https://zlib.net/zlib-1.4.tar.gz", "sha256": SHA256,
        "build": "MSVC Debug, CMake + Ninja, static zlib and test/infcover.c",
        "entries": ENTRIES, "targets": TARGETS, "pairs": len(ENTRIES) * len(TARGETS),
        "observed_pairs": len(endpoints(stacks)), "observed_stacks": sorted(stacks),
        "checked_stacks": len(stacks), "matched_stacks": len(matched),
        "unmatched": sorted(stacks - matched),
        "callmap_first": score(first, stacks),
        "callmap_equal_shortest_limit_5": score(shortest, stacks),
    }
    if clangd:
        commands = json.loads((root / "build/compile_commands.json").read_bytes())
        sources = [Path(command["file"]) for command in commands]
        assert len(sources) == 16
        paths = shortest_paths(clangd, root, root / "build", sources, positions, ENTRIES, CONTROLS)
        report["clangd_version"] = run(root, clangd, "--version").decode().splitlines()[0]
        report["clangd_incoming_equal_shortest"] = score(paths, stacks)
    return report


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("callmap", type=Path)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--clangd", type=Path)
    args = parser.parse_args()
    if hashlib.sha256(args.archive.read_bytes()).hexdigest() != SHA256:
        parser.error("expected the official zlib 1.4 tar.gz source archive")
    with tempfile.TemporaryDirectory() as tmp:
        with tarfile.open(args.archive) as archive:
            archive.extractall(tmp, filter="data")
        clangd = args.clangd.resolve() if args.clangd else None
        data = compare(args.callmap.resolve(), clangd, Path(tmp).resolve() / "zlib-1.4")
    args.output.write_text(json.dumps(data, indent=2) + "\n", encoding="utf8")
    print(f"{data['observed_pairs']} observed pairs, {len(data['observed_stacks'])} distinct stacks")
    for name, row in data.items():
        if isinstance(row, dict):
            print(name, row["observed_pairs_found"], "pairs found,",
                  row["pairs_with_matching_stack"], "with a matching stack")


if __name__ == "__main__":
    main()
