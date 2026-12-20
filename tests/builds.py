import argparse
import json
import subprocess
import tempfile
from pathlib import Path


def check(binary, root, system):
    def call(*args):
        return subprocess.check_output([binary, *args, root], text=True, encoding="utf8")

    (root / "inc dir").mkdir()
    (root / "inc dir/test.h").write_text("static int from_header(void) { return 5; }\n")
    (root / "main.c").write_text(
        '#if !BUILD_FLAG || (defined(_MSC_VER) && !defined(WIN32))\n'
        '#error missing flags\n'
        '#endif\n'
        '#include "test.h"\n'
        'int main(void) { return from_header(); }\n'
    )
    if system == "cmake":
        (root / "CMakeLists.txt").write_text(
            'cmake_minimum_required(VERSION 3.16)\n'
            'project(sample LANGUAGES C)\n'
            'add_executable(sample main.c)\n'
            'target_compile_definitions(sample PRIVATE BUILD_FLAG=1)\n'
            'target_include_directories(sample PRIVATE "inc dir")\n'
        )
        directory = root / "build"
    else:
        (root / "Makefile").write_text(
            'main.o: main.c\n\t$(CC) -DBUILD_FLAG=1 -I"inc dir" -c main.c -o main.o\n'
        )
        subprocess.run(["make"], cwd=root, check=True)
        directory = root
    database = directory / "compile_commands.json"
    preview = call("compdb")
    assert "Preview only" in preview and not database.exists()
    call("compdb", "--run")
    assert database.is_file()
    result = json.loads(call("index", "--json"))
    assert result["units"] == 1 and not result["broken"] and not result["failed"], result
    route = json.loads(call("path", "main", "from_header", "--json"))
    assert [step["sym"]["name"] for step in route["routes"][0]] == ["main", "from_header"]
    assert "inc dir" in route["routes"][0][-1]["sym"]["path"]


def check_targets(binary, root):
    def query(*args):
        raw = subprocess.check_output([binary, *args, root, "--json"], text=True, encoding="utf8")
        return json.loads(raw)

    (root / "common.c").write_text("int base(void) { return 1; }\n")
    (root / "driver.c").write_text(
        "int base(void);\n#if USE_DISK\nint disk(void) {return base();}\n"
        "#else\nint network(void) {return base();}\n#endif\n"
    )
    for mode in ("disk", "network"):
        (root / f"{mode}.c").write_text(f"int {mode}(void); int main(void) {{return {mode}();}}\n")
    (root / "CMakeLists.txt").write_text(
        "cmake_minimum_required(VERSION 3.16)\nproject(two C)\n"
        "add_library(sharedcode STATIC common.c)\n"
        "add_executable(storage disk.c driver.c)\ntarget_compile_definitions(storage PRIVATE USE_DISK=1)\n"
        "add_executable(client network.c driver.c)\ntarget_compile_definitions(client PRIVATE USE_DISK=0)\n"
        "target_link_libraries(storage PRIVATE sharedcode)\ntarget_link_libraries(client PRIVATE sharedcode)\n"
    )
    cmd = [binary, "compdb", root, "--target", "storage"]
    subprocess.check_output(cmd)
    assert not (root / "build").exists()
    subprocess.check_output([*cmd, "--run"])
    database = root / "build/compile_commands.json"
    original = database.read_bytes()
    for target, name in (("storage", "disk"), ("client", "network"), ("storage", "disk")):
        summary = query("index", "--target", target)
        assert summary["units"] == 3 and not summary["broken"], summary
        assert query("index", "--target", target)["parsed"] == 0
        route = query("path", "main", "base")["routes"][0]
        assert [s["sym"]["name"] for s in route] == ["main", name, "base"], route
        assert route[0]["path"] == name + ".c"
    missing = subprocess.run([binary, "index", root, "--target", "missing"], capture_output=True)
    assert missing.returncode and b"storage" in missing.stderr and b"client" in missing.stderr
    assert query("path", "main", "base")["routes"][0][1]["sym"]["name"] == "disk"
    assert query("index")["units"] == 4
    assert database.read_bytes() == original


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("systems", choices=("make", "cmake"), nargs="+")
    args = parser.parse_args()
    for system in args.systems:
        with tempfile.TemporaryDirectory(prefix="callmap project ") as tmp:
            check(args.binary.resolve(), Path(tmp), system)
        if system == "cmake":
            with tempfile.TemporaryDirectory(prefix="callmap targets ") as tmp:
                check_targets(args.binary.resolve(), Path(tmp))


if __name__ == "__main__":
    main()
