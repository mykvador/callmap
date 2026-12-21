import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def package(binary, deps, headers, output, msvc_redist=None):
    library = {"win32": "libclang.dll", "darwin": "libclang.dylib", "linux": "libclang.so"}[sys.platform]
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp) / "callmap"
        bin_dir = base / "bin"
        bin_dir.mkdir(parents=True)
        exe = bin_dir / binary.name
        shutil.copy2(binary, exe)
        shutil.copy2(deps / "clang/native" / library, bin_dir)
        if msvc_redist:
            for dll in ("msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"):
                shutil.copy2(msvc_redist / dll, bin_dir)
            (base / "NOTICE-MSVC.txt").write_text(
                "Microsoft Visual C++ Runtime for x64\n"
                "msvcp140.dll, vcruntime140.dll, vcruntime140_1.dll\n"
                "These files are subject to the Microsoft Software License Terms.\n"
                "https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution\n",
                encoding="utf8",
            )
        shutil.copytree(headers / "ziglang/lib/include", bin_dir / "resource/include")
        for asset in ["README.md", "LICENSE", "docs/linux-call-path.gif", "web/fonts/OFL.txt"]:
            (base / asset).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / asset, base / asset)
        license_file = next(deps.glob("libclang-*.dist-info/**/LICENSE.TXT"))
        shutil.copy2(license_file, base / "LICENSE-LLVM.txt")
        shutil.copy2(headers / "ziglang/LICENSE", base / "LICENSE-Zig.txt")
        env = os.environ.copy()
        env.pop("LIBCLANG_PATH", None)
        sample = base / "tests/fixtures/devices"
        shutil.copytree(ROOT / "tests/fixtures/devices", sample, ignore=shutil.ignore_patterns(".callmap"))
        project = Path(tmp) / "test project"
        shutil.copytree(sample, project)
        (project / "check.c").write_text("#include <stddef.h>\nsize_t count(void) {return 1;}\n")

        def query(*args):
            command = [exe, *args, project, "--json"]
            return json.loads(subprocess.check_output(command, env=env, cwd=tmp))

        index = query("index")
        if index["units"] != 6 or index["broken"] or index["failed"] or query("doctor")["errors"]:
            raise RuntimeError(f"Bundled parser failed: {index}")
        callback = query("path", "main", "on_event", "--indirect")["routes"][0]
        if len(callback[1]["evidence"]) != 2:
            raise RuntimeError("Missing callback assignments")
        stack = query("path", "main", "on_event", "--via", "dispatch", "--indirect", "--exact")
        if stack["routes"] != [callback]:
            raise RuntimeError("Callback stack does not match the indexed route")
        gap = query("path", "main", "on_event", "--indirect", "--exact")
        if gap["routes"] or gap["mismatch"]["at"] != 0:
            raise RuntimeError("Missing stack frame went undetected")
        update = query("path", "main", "device.refs", "--access", "update")["routes"][0]
        if update[1]["sym"]["name"] != "device_open" or update[1]["line"] != 27:
            raise RuntimeError("Missing field update")

        demo = base / "callmap-demo.html"
        subprocess.run([sys.executable, ROOT / "scripts/demo.py", exe, demo], env=env, cwd=tmp, check=True)
        if sys.platform == "linux":
            shutil.copy2(demo, output.parent / demo.name)
        shutil.make_archive(str(output), "zip" if sys.platform == "win32" else "gztar", tmp, "callmap")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("binary", type=Path)
    p.add_argument("deps", type=Path, help="pip --target directory for libclang==18.1.1")
    p.add_argument("headers", type=Path, help="pip --target directory for ziglang==0.13.0")
    p.add_argument("output", type=Path, help="archive name without extension")
    p.add_argument("--msvc-redist", type=Path, help="Visual Studio x64/Microsoft.VC143.CRT release directory")
    args = p.parse_args()
    if args.msvc_redist and sys.platform != "win32":
        p.error("--msvc-redist is only supported for Windows packages")
    package(args.binary, args.deps, args.headers, args.output.resolve(), args.msvc_redist)
