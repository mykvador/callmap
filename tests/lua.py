import argparse
import hashlib
import json
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

SHA256 = "4f18ddae154e793e46eeab727c59ef1c0c0c2b744e7b94219710d76f530629ae"
CMAKE = """cmake_minimum_required(VERSION 3.20)
project(lua C)
if(NOT MSVC)
  message(FATAL_ERROR "Run in an MSVC developer shell")
endif()
file(GLOB sources src/*.c)
list(FILTER sources EXCLUDE REGEX "/(lua|luac)[.]c$")
add_library(lualib STATIC ${sources})
if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/stack_capture.c")
  target_sources(lualib PRIVATE stack_capture.c)
  target_link_libraries(lualib PRIVATE dbghelp)
endif()
foreach(name lua luac)
  add_executable(${name} src/${name}.c)
  target_link_libraries(${name} PRIVATE lualib)
endforeach()
"""
STOPS = {
    "luac": ["f_call", "pmain", "luaL_loadfilex"],
    "lua": ["f_call", "pmain", "handle_script", "luaL_loadfilex"],
}


def run(root, *command):
    return subprocess.check_output(command, cwd=root, timeout=120)


def build_tracer(root, traced):
    shutil.copytree(root / "src", traced / "src")
    shutil.copyfile(root / "CMakeLists.txt", traced / "CMakeLists.txt")
    shutil.copy(Path(__file__).with_name("stack_capture.c"), traced)
    parser = traced / "src/lparser.c"
    source = parser.read_bytes()
    start = b"  LexState lexstate;\n  FuncState funcstate;"
    assert source.count(start) == 1
    probe = b"  { extern void trace_stack(void); trace_stack(); }"
    parser.write_bytes(source.replace(start, probe + start))
    run(traced, "cmake", "-B", "build", "-G", "Ninja", "-DCMAKE_BUILD_TYPE=Debug")
    run(traced, "cmake", "--build", "build")
    build = traced / "build"
    (build / "example.lua").write_text("local value = 3 * 5\nprint(value)\n", encoding="ascii")
    return build


def stack(build, program):
    flags = ["-p"] if program == "luac" else []
    result = subprocess.run(
        [build / f"{program}.exe", *flags, "example.lua"], cwd=build,
        capture_output=True, timeout=15, check=True,
    )
    if program == "lua":
        assert result.stdout.strip() == b"15"
    frames = []
    for row in reversed(result.stderr.decode("ascii").splitlines()):
        tag, name, file, line = row.split("\t")
        assert tag == "frame"
        frames.append({"name": name, "file": file, "line": int(line)})
    assert frames[0]["name"] == "main" and frames[-1]["name"] == "luaY_parser", frames
    return frames


def compare(query, program, observed):
    index = query("index", "--target", program)
    assert index["units"] == 33 and not index["broken"] and not index["failed"], index
    entries = [hit["path"] for hit in query("search", "main") if hit["name"] == "main"]
    assert entries == [f"src/{program}.c"], entries

    def route(stops):
        via = [arg for name in stops for arg in ("--via", name)]
        paths = query("path", "main", "luaY_parser", "--indirect", *via)
        assert not paths["limited"] and paths["routes"]
        return paths["routes"][0]

    shortest = [hop["sym"]["name"] for hop in route([])]
    hops = route(STOPS[program])
    names = [hop["sym"]["name"] for hop in hops]
    assert names == [frame["name"] for frame in observed], (names, observed)
    frames = [frame["name"] + "@src/" + frame["file"] for frame in observed]
    via = [arg for frame in frames[1:-1] for arg in ("--via", frame)]
    exact = query("path", frames[0], frames[-1], "--exact", "--indirect", *via)
    assert exact["routes"] == [hops], exact
    assert [Path(hop["path"]).name for hop in hops] == [frame["file"] for frame in observed]
    dispatch = names.index("luaD_precall")
    call = hops[dispatch + 1]
    sites = [hops[dispatch]["line"]]
    sites.extend(b["line"] for b in call["bindings"] if b["at"] == dispatch)
    line = observed[dispatch]["line"]
    assert sorted(sites) == [599, 602] and line == 602, (sites, line)
    match = next((b for b in call["bindings"] if b["at"] == dispatch and b["line"] == line), call)
    assignments = [
        [e["slot"]["name"], e["value"]["name"], e["path"], e["line"]]
        for e in match["evidence"]
    ]
    assert [(item[2], item[3]) for item in assignments] == [
        ("src/ldo.c", 602), ("src/lapi.c", 582), (f"src/{program}.c", 204 if program == "luac" else 678)
    ], assignments
    return {
        "target": program, "units": index["units"], "observed_stack": observed,
        "shortest_path": shortest, "required_stops": STOPS[program], "path_with_stops": names,
        "calls": len(names) - 1, "dispatch_candidates": sites, "observed_dispatch_line": line,
        "assignment_chain": assignments,
    }


def check(binary, root, traced):
    def query(*args):
        return json.loads(run(root, binary, *args, "--json", "."))

    (root / "CMakeLists.txt").write_text(CMAKE, encoding="ascii")
    run(root, binary, "compdb", ".", "--run", "--", "-G", "Ninja", "-DCMAKE_BUILD_TYPE=Debug")
    index = query("index")
    assert index["units"] == 34 and not index["broken"] and not index["failed"], index
    entries = sorted((h["path"], h["line"]) for h in query("search", "main") if h["name"] == "main")
    assert entries == [("src/lua.c", 670), ("src/luac.c", 196)], entries
    impact = query("impact", "lua_State.status", "--access", "write", "--depth", "1")
    writes = sorted((row["sym"]["path"], row["site"]["line"]) for row in impact["rows"])
    assert writes == [
        ("src/ldo.c", 119), ("src/ldo.c", 800), ("src/ldo.c", 866), ("src/ldo.c", 895),
        ("src/lstate.c", 263), ("src/lstate.c", 332),
    ], writes
    build = build_tracer(root, traced)
    return {
        "source": "https://www.lua.org/ftp/lua-5.4.8.tar.gz", "sha256": SHA256,
        "build": "MSVC Debug, CMake + Ninja", "units": index["units"],
        "main": entries, "lua_State.status_writers": writes,
        "input": (build / "example.lua").read_text(encoding="ascii"),
        "cases": [compare(query, program, stack(build, program)) for program in STOPS],
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("callmap", type=Path)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if hashlib.sha256(args.archive.read_bytes()).hexdigest() != SHA256:
        parser.error("expected the unmodified Lua 5.4.8 source archive from lua.org")
    with tempfile.TemporaryDirectory() as tmp:
        with tarfile.open(args.archive) as archive:
            archive.extractall(tmp, filter="data")
        data = check(args.callmap.resolve(), Path(tmp) / "lua-5.4.8", Path(tmp) / "traced")
    if args.output:
        args.output.write_text(json.dumps(data, indent=2) + "\n", encoding="utf8")
    for case in data["cases"]:
        print(f"{case['target']}: {case['calls']} calls match the stack with stops, "
              f"shortest path has {len(case['shortest_path']) - 1} calls")


if __name__ == "__main__":
    main()
