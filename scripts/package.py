"""Bundle an existing release binary with libclang and Clang's builtin headers."""
import argparse
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def package(binary, deps, headers, output):
    library = {"win32": "libclang.dll", "darwin": "libclang.dylib", "linux": "libclang.so"}[sys.platform]
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp) / "callmap"
        bin_dir = base / "bin"
        bin_dir.mkdir(parents=True)
        exe = bin_dir / binary.name
        shutil.copy2(binary, exe)
        shutil.copy2(deps / "clang/native" / library, bin_dir)
        shutil.copytree(headers / "ziglang/lib/include", bin_dir / "resource/include")
        for asset in ["README.md", "LICENSE", "docs/linux-call-path.gif", "web/fonts/OFL.txt"]:
            (base / asset).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / asset, base / asset)
        license_file = next(deps.glob("libclang-*.dist-info/**/LICENSE.TXT"))
        shutil.copy2(license_file, base / "LICENSE-LLVM.txt")
        shutil.copy2(headers / "ziglang/LICENSE", base / "LICENSE-Zig.txt")
        # Check the installed layout, without any developer environment overrides.
        env = os.environ.copy()
        env.pop("LIBCLANG_PATH", None)
        project = Path(tmp) / "example"
        shutil.copytree(ROOT / "tests/fixtures/devices", project, ignore=shutil.ignore_patterns(".callmap"))
        (project / "check.c").write_text("#include <stddef.h>\nsize_t count(void) {return 1;}\n")
        subprocess.run([exe, "index", project], check=True, env=env, cwd=tmp)
        conn = sqlite3.connect(project / ".callmap/index.db")
        errors, count = conn.execute("SELECT sum(errors),count(*) FROM units").fetchone()
        edges = conn.execute("SELECT count(*) FROM edges WHERE kind=1").fetchone()[0]
        conn.close()
        if errors or count != 6 or not edges:
            raise RuntimeError(f"Bundled parser failed ({count} units, {errors} errors, {edges} calls)")
        shutil.make_archive(str(output), "zip" if sys.platform == "win32" else "gztar", tmp, "callmap")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("binary", type=Path)
    p.add_argument("deps", type=Path, help="pip --target directory for libclang==18.1.1")
    p.add_argument("headers", type=Path, help="pip --target directory for ziglang==0.13.0")
    p.add_argument("output", type=Path, help="archive name without extension")
    args = p.parse_args()
    package(args.binary, args.deps, args.headers, args.output.resolve())
