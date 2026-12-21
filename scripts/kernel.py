import argparse
from collections import Counter
from contextlib import closing
import json
import sqlite3
import statistics
import subprocess
import tempfile
import time
import urllib.request
from pathlib import Path


def run(binary, root, *args):
    start = time.monotonic()
    result = subprocess.check_output([binary, *args, root, "--json"])
    elapsed = time.monotonic() - start
    data = json.loads(result)
    data["wall_seconds"] = round(elapsed, 4)
    return data


def sample_sites(root, sample, length=None):
    with closing(sqlite3.connect(root / ".callmap/index.db")) as conn:
        return conn.execute(
            "SELECT o.rowid FROM occurrences o JOIN units u ON o.unit=u.id "
            "WHERE u.file=? AND o.start<? AND o.file=(SELECT id FROM files WHERE path=?) "
            "ORDER BY o.rowid",
            (str(sample), length if length is not None else sample.stat().st_size, str(sample)),
        ).fetchall()


def live_edits(binary, root, sample, database=None, preview_seconds=0):
    baseline = sample_sites(root, sample)
    started = time.monotonic()
    original = sample.read_bytes()
    command = [binary, "open", root, "--watch", "--port", "0", "--no-browser"]
    if database:
        command.extend(["-p", database])
    process = subprocess.Popen(command, stderr=subprocess.PIPE, text=True, encoding="utf8")
    try:
        for line in process.stderr:
            if line.startswith("serving on "):
                url = line.split()[2].rstrip(",") + "api/"
                break
            print(line, end="")
        else:
            raise RuntimeError("watch server did not start")

        def get(path):
            with urllib.request.urlopen(url + path, timeout=90) as response:
                return json.load(response)

        revision = get("revision")
        startup = time.monotonic() - started
        started = time.monotonic()
        overview = get("overview")
        overview_seconds = time.monotonic() - started
        assert not overview["broken"]
        preview = {}
        if preview_seconds:
            with closing(sqlite3.connect(root / ".callmap/index.db")) as conn:
                file_id, = conn.execute("SELECT id FROM files WHERE path=?", (str(sample),)).fetchone()
            started = time.monotonic()
            view = get(f"file?id={file_id}")
            assert not view["stale"] and view["text"].encode() == original
            preview["open_file_seconds"] = round(time.monotonic() - started, 4)
            time.sleep(preview_seconds)
            preview["reading_seconds"] = preview_seconds
            assert get("revision") == revision
        edits = []
        revisions = []
        searches = []
        trials = 5
        for i in range(trials + 1):
            name = f"callmap_live_{i}"
            code = f"\nstatic void {name}(void) {{}}\nstatic void callmap_from(void) {{ {name}(); }}\n"
            start = time.monotonic()
            sample.write_bytes(original + code.encode() if i < trials else original)
            while get("revision") == revision:
                if time.monotonic() - start > 30:
                    raise TimeoutError("index revision did not change")
                time.sleep(0.01)
            revision = get("revision")
            ready = time.monotonic()
            hits = [row for row in get("search?q=callmap_live_") if row["name"].startswith("callmap_live_")]
            finished = time.monotonic()
            elapsed = round(finished - start, 4)
            if i == trials:
                assert not hits
                break
            assert [hit["name"] for hit in hits] == [name], hits
            entry = get("search?q=callmap_from")[0]
            path = get(f"paths?from={entry['id']}&to={hits[0]['id']}")
            assert len(path["routes"][0]) == 2
            revisions.append(round(ready - start, 4))
            searches.append(round(finished - ready, 4))
            edits.append(elapsed)
            print("Live refresh", elapsed, "s, search", searches[-1], "s", flush=True)
        final = sample_sites(root, sample)
        if final != baseline:
            print("Stable original sites", len(set(final) & set(baseline)), "of", len(baseline),
                  "remaining", len(final), flush=True)
        return {
            **preview,
            "same_ids": final == baseline,
            "unchanged_sites": len(baseline),
            "startup_seconds": round(startup, 4),
            "overview_seconds": round(overview_seconds, 4),
            "edit_to_revision_seconds": revisions,
            "search_seconds": searches,
            "edit_to_search_seconds": edits,
            "median_edit_to_search_seconds": statistics.median(edits),
            "median_after_first_seconds": statistics.median(edits[1:]),
        }
    finally:
        process.terminate()
        process.wait()
        if sample.read_bytes() != original:
            sample.write_bytes(original)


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

    baseline = sample_sites(root, sample)
    assert len(baseline) > 100
    try:
        for i in range(3):
            function = f"callmap_probe_{i}"
            extra = f"\nstatic void {function}(void) {{}}\nstatic void callmap_entry(void) {{ {function}(); }}\n"
            sample.write_bytes(original + extra.encode())
            edit = index()
            print("One edit", edit, flush=True)
            assert edit["parsed"] == 1 and not edit["broken"]
            assert sample_sites(root, sample, len(original)) == baseline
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
    with closing(sqlite3.connect(root / ".callmap/index.db")) as conn:
        for table in ("symbols", "edges"):
            count, = conn.execute(f"SELECT count(*) FROM {table}").fetchone()
            assert count == restored[table], (table, count, restored[table])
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


def check_write_path(binary, root):
    route = run(binary, root, "path", "ksys_write@fs/read_write.c",
                "ext4_file_write_iter@fs/ext4/file.c", "--indirect",
                "--via", "vfs_write@fs/read_write.c", "--via", "new_sync_write@fs/read_write.c")
    assert route["routes"] and not route["limited"], route
    hops = route["routes"][0]
    names = [h["sym"]["name"] for h in hops]
    assert names == ["ksys_write", "vfs_write", "new_sync_write", "ext4_file_write_iter"], names
    assert hops[2]["via"]["name"] == "write_iter"
    assert any(e["value"]["name"] == names[-1] for e in hops[2]["evidence"])
    print("Ext4 path", names, route["wall_seconds"], "s")
    return {"wall_seconds": route["wall_seconds"], "steps": hops}


def unit_facts(root, sample):
    with closing(sqlite3.connect(root / ".callmap/index.db")) as conn:
        sites = conn.execute("""
            SELECT substr(f.path,?),o.start,o.line,s.name,s.usr,o.role,c.name,r.name,o.element
            FROM occurrences o JOIN units u ON u.id=o.unit JOIN files f ON f.id=o.file
            JOIN symbols s ON s.id=o.symbol LEFT JOIN symbols c ON c.id=o.container
            LEFT JOIN symbols r ON r.id=o.receiver WHERE u.file=?
        """, (len(str(root)) + 2, str(sample))).fetchall()
        includes = conn.execute("""
            SELECT f.path,d.reached FROM unit_deps d JOIN files f ON f.id=d.file
            JOIN units u ON u.id=d.unit WHERE u.file=?
        """, (str(sample),)).fetchall()
        assignments = conn.execute("""
            SELECT f.path,a.start,a.line,s.usr,v.usr,c.usr,a.element
            FROM assigns a JOIN units u ON u.id=a.unit JOIN files f ON f.id=a.file
            JOIN symbols s ON s.id=a.slot JOIN symbols v ON v.id=a.value
            LEFT JOIN symbols c ON c.id=a.container WHERE u.file=?
        """, (str(sample),)).fetchall()
    return Counter(sites), Counter(includes), Counter(assignments)


def preflight(binary, root, scratch):
    if (root / ".callmap").exists():
        raise ValueError("Use a disposable kernel build without an existing index")
    files = {"kernel/fork.c", "fs/ext4/file.c", "mm/memory.c", "fs/read_write.c", "init/main.c"}
    sources = {root / name for name in files}
    entries = json.loads((root / "compile_commands.json").read_text())
    subset = [e for e in entries if (Path(e["directory"]) / e["file"]).resolve() in sources]
    database = scratch / "compile_commands.json"
    database.write_text(json.dumps(subset))
    sample = root / "kernel/fork.c"
    first = run(binary, root, "index", "-p", database)
    print("Sample index", first, flush=True)
    assert not first["broken"] and first["units"] >= 3
    if (root / "fs/ext4/file.o").is_file():
        check_write_path(binary, root)
    before = unit_facts(root, sample)
    timings = live_edits(binary, root, sample, database)
    print("Sample watch", timings, flush=True)
    after = unit_facts(root, sample)
    for label, old, new in zip(("sites", "includes", "assignments"), before, after):
        for sign, diff in (("removed", old - new), ("added", new - old)):
            print(label, sign, sum(diff.values()), "examples", list(diff)[:8], flush=True)
    assert before == after, "Watching changed the unit after restoring the source"
    assert timings["same_ids"]
    (root / ".callmap").rename(scratch / "probe-index")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Measure a disposable Linux kernel build")
    parser.add_argument("binary", type=Path)
    parser.add_argument("root", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--preview", action="store_true",
                        help="also measure edits after opening the source for two seconds")
    args = parser.parse_args()
    binary, root = args.binary.resolve(), args.root.resolve()
    with tempfile.TemporaryDirectory(dir=root.parent) as scratch:
        preflight(binary, root, Path(scratch))
    summary = benchmark(binary, root)
    args.output.write_text(json.dumps(summary, indent=2) + "\n")
    summary["watch"] = live_edits(binary, root, root / "kernel/fork.c")
    args.output.write_text(json.dumps(summary, indent=2) + "\n")
    assert summary["watch"]["same_ids"]
    if args.preview:
        preview = live_edits(binary, root, root / "kernel/fork.c", preview_seconds=2)
        assert preview["same_ids"]
        summary["watch_after_open"] = preview
        args.output.write_text(json.dumps(summary, indent=2) + "\n")
    final = run(binary, root, "index")
    assert final["parsed"] == 0
    for key in ("symbols", "references", "edges", "broken"):
        assert final[key] == summary["first"][key], (key, final[key], summary["first"][key])
    if (root / "fs/ext4/file.o").is_file():
        summary["ext4"] = check_write_path(binary, root)
        args.output.write_text(json.dumps(summary, indent=2) + "\n")
