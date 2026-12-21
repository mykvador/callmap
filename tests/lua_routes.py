import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile

from lua import CMAKE, SHA256, run

TARGETS = {
    "lauxlib.c": ["luaL_error"],
    "lcode.c": ["luaK_code"],
    "ldebug.c": ["luaG_runerror"],
    "ldo.c": ["luaD_throw", "luaD_growstack", "luaD_precall"],
    "lfunc.c": ["luaF_newproto"],
    "lgc.c": ["luaC_newobj"],
    "lstring.c": ["luaS_newlstr"],
    "ltable.c": ["luaH_new", "luaH_set"],
    "ltm.c": ["luaT_callTM"],
    "lvm.c": ["luaV_concat", "luaV_execute"],
}
EXAMPLE = """local result = {}
local mt = {__newindex = function(_, key, value) result[key] = value end}
local view = setmetatable({}, mt)
for i = 1, 4 do view["item" .. i] = i * i end
local function depth(n)
  if n == 0 then return 0 end
  return 1 + depth(n - 1)
end
assert(depth(48) == 48)
assert(not pcall(function() return nil + 1 end))
assert(not pcall(function() return string.rep("x", {}) end))
assert(load("return 'a' .. 'b'")() == "ab")
collectgarbage()
print(result.item4)
"""


LIBRARIES = {
    "lapi.c": ["lua_pushlstring", "lua_getfield"],
    "ldo.c": ["lua_resume"],
    "lvm.c": ["luaV_finishget"],
    "ltable.c": ["luaH_getint"],
    "lparser.c": ["luaY_parser"],
    "lstrlib.c": ["str_format", "str_pack"],
    "lstate.c": ["lua_newthread"],
}
LIBRARY_EXAMPLE = """local function words()
  return coroutine.wrap(function()
    for token in string.gmatch("one two three four five", "%a+") do
      coroutine.yield(string.upper(token))
    end
  end)
end
local t = {}
for word in words() do t[#t + 1] = word end
table.sort(t, function(a, b) return a > b end)
assert(table.concat(t, ",") == "TWO,THREE,ONE,FOUR,FIVE")
local bytes = string.pack("<i4s2", 12345, t[1])
local n, name = string.unpack("<i4s2", bytes)
assert(n == 12345 and name == t[1])
local log = {}
setmetatable(log, {__index = function(_, key)
  return string.format("missing:%s", key)
end})
assert(log.first == "missing:first")
local function compute(x) return x ^ 3 end
assert(load(string.dump(compute))(3) == 27)
local keep = {}
for i = 1, 15 do keep[i] = string.rep(t[i % 5 + 1], i * 20) end
local ok, err = xpcall(function() error("test") end, debug.traceback)
assert(not ok and string.find(err, "test"))
assert(utf8.len(utf8.char(76, 117, 97)) == 3)
print(#keep + 1)
"""


def observe(root, traced, example=EXAMPLE, targets=TARGETS):
    shutil.copytree(root / "src", traced / "src")
    shutil.copyfile(root / "CMakeLists.txt", traced / "CMakeLists.txt")
    shutil.copy(Path(__file__).with_name("stack_capture.c"), traced)
    for file, names in targets.items():
        path = traced / "src" / file
        code = path.read_text(encoding="utf8")
        for name in names:
            pattern = r"^\w[^;{}()\n]*\b" + name + r"\s*\([^;{}]*\)\s*\{"
            probe = " { extern void trace_stack(void); trace_stack(); }"
            code, count = re.subn(pattern, lambda m: m[0] + probe, code, flags=re.M)
            assert count == 1, name
        path.write_text(code, encoding="utf8")
    run(traced, "cmake", "-B", "build", "-G", "Ninja", "-DCMAKE_BUILD_TYPE=Debug")
    run(traced, "cmake", "--build", "build", "--target", "lua")
    build = traced / "build"
    (build / "example.lua").write_text(example, encoding="ascii")
    result = subprocess.run([build / "lua.exe", "example.lua"], cwd=build, capture_output=True,
                            timeout=60, check=True)
    assert result.stdout.strip() == b"16"
    pairs = defaultdict(set)
    observed = set()
    stack = []
    for row in result.stderr.decode("ascii").splitlines():
        tag, name, file, _ = row.split("\t")
        assert tag == "frame"
        stack.append(f"{name}@src/{file}")
        if name == "main":
            observed.add(stack[0].split("@")[0])
            for calls in range(2, min(7, len(stack))):
                route = tuple(reversed(stack[:calls + 1]))
                if len(set(route)) == len(route):
                    pairs[route[0], route[-1]].add(route)
            stack.clear()
    assert not stack and pairs
    return sorted(observed), pairs


def compare(root, binary, pairs, jobs, verify):
    def query(*args):
        return json.loads(run(root, binary, *args, "--json", "."))

    index = query("index", "--target", "lua", "-j", str(jobs))
    assert index["units"] == 33 and not index["broken"] and not index["failed"]
    cases = []
    missing = []
    checked = 0
    limit = 10 if verify else 5
    for (src, dst), observed in sorted(pairs.items()):
        result = query("path", src, dst, "--limit", str(limit), "--indirect")
        assert not result["limited"]
        routes = [
            tuple(h["sym"]["name"] + "@" + (h["sym"]["path"] or "") for h in route)
            for route in result["routes"]
        ]
        if verify:
            for path in sorted(observed):
                via = [arg for fn in path[1:-1] for arg in ("--via", fn)]
                exact = query("path", src, dst, "--indirect", "--exact", *via)
                assert not exact["limited"]
                checked += 1
                if not exact["routes"]:
                    missing.append({"path": path, "mismatch": exact["mismatch"]})
                else:
                    assert len(exact["routes"]) == 1
                    assert tuple(h["sym"]["name"] + "@" + (h["sym"]["path"] or "")
                                 for h in exact["routes"][0]) == path
        rank = next((i for i, route in enumerate(routes, 1) if route in observed), None)
        cases.append({
            "from": src, "to": dst, "first": routes[0] if routes else None,
            "first_matches": rank == 1, "any_matches": rank is not None and rank <= 5,
            "first_observed_rank": rank,
        })
    return {
        "checked_stacks": checked, "matched_stacks": checked - len(missing), "unmatched": missing,
        "pairs": len(cases), "reachable": sum(c["first"] is not None for c in cases),
        "first_matches": sum(c["first_matches"] for c in cases),
        "any_matches": sum(c["any_matches"] for c in cases),
        "matches_by_limit": [sum((c["first_observed_rank"] or limit + 1) <= n for c in cases)
                             for n in range(1, limit + 1)],
        "cases": cases,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("callmap", type=Path)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("--libraries", action="store_true",
                        help="test a second workload, excluding pairs seen in the first")
    args = parser.parse_args()
    if hashlib.sha256(args.archive.read_bytes()).hexdigest() != SHA256:
        parser.error("expected the unmodified Lua 5.4.8 source archive")
    with tempfile.TemporaryDirectory() as tmp:
        with tarfile.open(args.archive) as archive:
            archive.extractall(tmp, filter="data")
        root = Path(tmp).resolve() / "lua-5.4.8"
        (root / "CMakeLists.txt").write_text(CMAKE, encoding="ascii")
        observed, pairs = observe(root, root.parent / "traced")
        example = EXAMPLE
        if args.libraries:
            example = LIBRARY_EXAMPLE
            targets = {file: names.copy() for file, names in TARGETS.items()}
            for file, names in LIBRARIES.items():
                targets.setdefault(file, []).extend(names)
            observed, more = observe(root, root.parent / "libraries", example, targets)
            pairs = {pair: paths for pair, paths in more.items() if pair not in pairs}
            assert pairs
        print(len(observed), "targets reached,", len(pairs), "pairs", flush=True)
        run(root, args.callmap.resolve(), "compdb", ".", "--run", "--", "-G", "Ninja",
            "-DCMAKE_BUILD_TYPE=Debug")
        report = {
            "sha256": SHA256, "input": example, "only_new_pairs": args.libraries, "observed_targets": observed,
            "observed_paths": sorted(p for routes in pairs.values() for p in routes),
        }
        for key, binary in (("baseline", args.baseline), ("current", args.callmap)):
            if binary is not None:
                report[key] = score = compare(root, binary.resolve(), pairs, args.jobs, key == "current")
                (root / ".callmap").rename(root.parent / key)
                print(key, {k: v for k, v in score.items() if k not in ("cases", "unmatched")}, flush=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    main()
