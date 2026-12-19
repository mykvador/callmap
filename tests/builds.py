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


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("systems", choices=("make", "cmake"), nargs="+")
    args = parser.parse_args()
    for system in args.systems:
        with tempfile.TemporaryDirectory(prefix="callmap project ") as tmp:
            check(args.binary.resolve(), Path(tmp), system)


if __name__ == "__main__":
    main()
