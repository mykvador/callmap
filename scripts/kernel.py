import argparse
import json
import sqlite3
import statistics
import subprocess
import time
from pathlib import Path


def run(binary, root, *args):
    start = time.monotonic()
    result = subprocess.check_output([binary, *args, root, "--json"])
    elapsed = time.monotonic() - start
    data = json.loads(result)
    data["wall_seconds"] = round(elapsed, 4)
    return data


def benchmark(binary, root):
    entries = json.loads((root / "compile_commands.json").read_text())
    sources = {(Path(e["directory"]) / e["file"]).resolve() for e in entries if e["file"].endswith(".c")}
    if (root / ".callmap").exists():
        raise ValueError("Run this benchmark on a fresh disposable kernel build")
    sample = (root / "kernel/fork.c").resolve()
    if sample not in sources:
        raise ValueError("kernel/fork.c missing from compilation database")

    def index():
        return run(binary, root, "index")

    print(f"Compiling index for {len(sources)} C files", flush=True)
    first = index()
    print("Initial index", first, flush=True)
    doctor = run(binary, root, "doctor", "--limit", "8")
    print("Diagnostics", json.dumps(doctor, indent=2), flush=True)
    assert not first["broken"]
    assert first["units"] == len(sources) and first["units"] > 354
    assert not first["failed"]
    warm = index()
    print("No changes", warm, flush=True)
    assert warm["parsed"] == 0
    edits = []
    timings = []
    original = sample.read_bytes()

    def original_sites():
        with sqlite3.connect(root / ".callmap/index.db") as conn:
            return conn.execute(
                "SELECT o.rowid FROM occurrences o JOIN units u ON o.unit=u.id "
                "WHERE u.file=? AND o.start<? AND o.file=(SELECT id FROM files WHERE path=?) "
                "ORDER BY o.rowid",
                (str(sample), len(original), str(sample)),
            ).fetchall()

    baseline = original_sites()
    assert len(baseline) > 100
    try:
        for i in range(3):
            function = f"callmap_probe_{i}"
            extra = f"\nstatic void {function}(void) {{}}\nstatic void callmap_entry(void) {{ {function}(); }}\n"
            sample.write_bytes(original + extra.encode())
            edit = index()
            print("One edit", edit, flush=True)
            assert edit["parsed"] == 1 and not edit["broken"]
            assert original_sites() == baseline
            added = run(binary, root, "path", "callmap_entry", function)
            assert len(added["routes"][0]) == 2
            edits.append(edit["wall_seconds"])
            timings.append(edit["timings"])
    finally:
        sample.write_bytes(original)
    restored = index()
    for key in ["symbols", "references", "edges", "broken"]:
        assert first[key] == restored[key], (key, first[key], restored[key])
    route = run(binary, root, "path", "vfs_write@fs/read_write.c", "new_sync_write@fs/read_write.c")
    assert len(route["routes"][0]) == 2
    writers = run(binary, root, "impact", "file.f_pos@include/linux/fs.h", "--access", "write", "--depth", "1")
    assert writers["immediate"] > 0
    writer = writers["rows"][0]
    start = "#" + str(writer["sym"]["id"])
    access = run(binary, root, "path", start, "file.f_pos@include/linux/fs.h", "--access", "write")["routes"][0]
    assert len(access) == 2 and access[0]["access"] & 16
    assert access[0]["line"] == writer["site"]["line"]
    print("Field write", access[0]["sym"]["name"], access[0]["path"], access[0]["line"])
    print("Route", [hop["sym"]["name"] for hop in route["routes"][0]])
    print("Median edit including process startup", statistics.median(edits), "s")
    return {
        "c_units": len(sources),
        "database_bytes": (root / ".callmap/index.db").stat().st_size,
        "first": first,
        "warm": warm,
        "unchanged_sites": len(baseline),
        "median_edit_seconds": statistics.median(edits),
        "edit_seconds": edits,
        "edit_timings": timings,
        "f_pos_writers": writers["immediate"],
        "field_access": {
            "symbol": access[0]["sym"]["name"],
            "file": access[0]["path"],
            "line": access[0]["line"],
        },
        "route_seconds": route["wall_seconds"],
        "diagnostics": doctor,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Measure a disposable Linux kernel build")
    parser.add_argument("binary", type=Path)
    parser.add_argument("root", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    summary = benchmark(args.binary.resolve(), args.root.resolve())
    args.output.write_text(json.dumps(summary, indent=2) + "\n")
