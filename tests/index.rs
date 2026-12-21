use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use rusqlite::Connection;

fn copy_fixture(name: &str, test: &str) -> PathBuf {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let dst = std::env::temp_dir().join(format!("callmap-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dst);
    std::fs::create_dir_all(&dst).unwrap();
    for e in std::fs::read_dir(&src).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_file() {
            std::fs::copy(e.path(), dst.join(e.file_name())).unwrap();
        }
    }
    dst
}

fn index(root: &Path) {
    let out = Command::new(env!("CARGO_BIN_EXE_callmap"))
        .arg("index")
        .arg(root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn edges(root: &Path) -> BTreeSet<(String, u8, String)> {
    let conn = Connection::open(root.join(".callmap/index.db")).unwrap();
    let mut st = conn
        .prepare(
            "SELECT s.name, s.usr, e.kind, d.name, d.usr FROM edges e
             JOIN symbols s ON s.id = e.src JOIN symbols d ON d.id = e.dst",
        )
        .unwrap();
    let label = |name: String, usr: String| match usr.split_once(".c@F@") {
        Some((file, _)) => format!("{}:{name}", file.trim_start_matches("c:")),
        None => name,
    };
    st.query_map([], |r| {
        Ok((
            label(r.get(0)?, r.get(1)?),
            r.get(2)?,
            label(r.get(3)?, r.get(4)?),
        ))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

const CALL: u8 = 1;
const CALL_VIA: u8 = 2;
const HOLDS: u8 = 3;

#[test]
fn forward_declarations_keep_their_location_after_an_edit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for name in ["origin.h", "common.h", "third.h"] {
        std::fs::write(root.join(name), "#pragma once\nstruct handle;\n").unwrap();
    }
    std::fs::write(
        root.join("a.c"),
        "#include \"origin.h\"\n#include \"common.h\"\nstruct handle *a;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("b.c"),
        "#include \"common.h\"\n#include \"third.h\"\nstruct handle *b;\n",
    )
    .unwrap();
    let main = root.join("c.c");
    let source = "#include \"common.h\"\nstruct handle *c;\n";
    let locations = || {
        index(root);
        Connection::open(root.join(".callmap/index.db"))
            .unwrap()
            .prepare(
                "SELECT s.usr, f.path, s.start FROM symbols s JOIN files f ON f.id=s.file
                      WHERE s.name='handle' ORDER BY s.usr",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    std::fs::write(&main, source).unwrap();
    let clean = locations();
    assert_eq!(clean.len(), 2);
    std::fs::write(&main, format!("{source}\n")).unwrap();
    assert_eq!(clean, locations());
}

#[test]
fn unused_unnamed_parameters_do_not_accumulate_after_an_edit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let main = root.join("main.c");
    std::fs::write(root.join("side.c"), "void side(void) {}\n").unwrap();
    let source = "int process(int, int);\nint enter(void) {return process(1,2);}\n";
    std::fs::write(&main, source).unwrap();
    let symbols = || {
        index(root);
        Connection::open(root.join(".callmap/index.db"))
            .unwrap()
            .prepare("SELECT usr FROM symbols ORDER BY usr")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let clean = symbols();
    for i in 1..=3 {
        std::fs::write(&main, format!("{source}{}", " ".repeat(i))).unwrap();
        assert_eq!(clean, symbols());
    }
}

#[test]
fn parameter_spelling_follows_the_local_declaration() {
    let root = copy_fixture("devices", "param-spelling");
    std::fs::write(
        root.join("params.c"),
        "int different_names(int A);\nint different_names(int actual) { return actual; }\n",
    )
    .unwrap();
    index(&root);
    let conn = Connection::open(root.join(".callmap/index.db")).unwrap();
    let uses = conn
        .prepare(
            "SELECT o.len, o.role & 512 FROM occurrences o
             JOIN symbols s ON o.symbol = s.id JOIN symbols p ON p.id = s.parent
             WHERE p.name = 'different_names' AND s.kind = 10 ORDER BY o.start",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get::<_, i32>(0)?, row.get::<_, i32>(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(uses, [(1, 0), (6, 0), (6, 0)]);
    drop(conn);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn resolves_calls_through_pointers() {
    let root = copy_fixture("devices", "pointers");
    index(&root);
    let got = edges(&root);
    let want = [
        ("main", CALL, "register_handler"),
        ("main", CALL, "main:tick"),
        ("disk:disk_open", CALL, "disk:helper"),
        ("net:net_open", CALL, "net:helper"),
        ("device_open", CALL_VIA, "open"),
        ("open", HOLDS, "disk:disk_open"),
        ("open", HOLDS, "net:net_open"),
        ("close", HOLDS, "net:net_close"),
        ("dispatch", CALL_VIA, "handler"),
        ("handler", HOLDS, "fn"),
        ("fn", HOLDS, "main:on_event"),
        ("main", CALL_VIA, "run"),
        ("run", HOLDS, "main:cmd_list"),
        ("run", HOLDS, "main:cmd_quit"),
        ("syscalls", HOLDS, "main:device_open_minor"),
        ("fire", CALL_VIA, "event_handlers"),
        ("event_handlers", HOLDS, "events:on_boot"),
        ("event_handlers", HOLDS, "events:on_halt"),
    ];
    let missing: Vec<_> = want
        .iter()
        .filter(|(a, k, b)| !got.contains(&(a.to_string(), *k, b.to_string())))
        .collect();
    assert!(missing.is_empty(), "missing {missing:?}\ngot {got:#?}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn reindexing_an_edited_file_gives_the_same_graph() {
    let root = copy_fixture("devices", "reindex");
    index(&root);
    let before = edges(&root);

    let disk = root.join("disk.c");
    let text = std::fs::read_to_string(&disk).unwrap();
    std::fs::write(&disk, format!("{text}\n")).unwrap();
    index(&root);
    assert_eq!(before, edges(&root));

    std::fs::remove_file(root.join("names.c")).unwrap();
    index(&root);
    let mut without = before.clone();
    without.retain(|(from, _, _)| from != "names.c");
    assert_ne!(without, before);
    assert_eq!(without, edges(&root));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn source_files_stay_in_the_index() {
    let root = copy_fixture("devices", "files");
    index(&root);
    let conn = Connection::open(root.join(".callmap/index.db")).unwrap();
    let mut st = conn
        .prepare("SELECT name FROM symbols WHERE kind = 0 ORDER BY name")
        .unwrap();
    let files: Vec<String> = st
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for name in ["disk.c", "events.c", "main.c", "names.c", "net.c", "ops.h"] {
        assert!(
            files.iter().any(|f| f == name),
            "{name} missing from {files:?}"
        );
    }
    let dangling: i64 = conn
        .query_row(
            "SELECT count(*) FROM edges
             WHERE src NOT IN (SELECT id FROM symbols) OR dst NOT IN (SELECT id FROM symbols)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dangling, 0);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn definitions_move_with_their_file() {
    let root = copy_fixture("devices", "moved");
    index(&root);
    let line = |root: &Path| -> i64 {
        Connection::open(root.join(".callmap/index.db"))
            .unwrap()
            .query_row(
                "SELECT line FROM symbols WHERE name = 'disk_open' AND kind = 1",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let before = line(&root);
    let disk = root.join("disk.c");
    let text = std::fs::read_to_string(&disk).unwrap();
    std::fs::write(&disk, format!("\n\n\n{text}")).unwrap();
    index(&root);
    assert_eq!(line(&root), before + 3);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn separates_programs_and_rejoins_unique_definitions() {
    let root = copy_fixture("devices", "programs");
    for (dir, n) in [("a", 1), ("b", 2)] {
        std::fs::create_dir(root.join(dir)).unwrap();
        std::fs::write(root.join(dir).join("app.c"),format!(
            "static int helper(void){{return {n};}}\nint run(void){{return helper();}}\nint main(void){{return run();}}\n"
        )).unwrap();
    }
    std::fs::write(
        root.join("client.c"),
        "int run(void); int client(void){ return run(); }",
    )
    .unwrap();
    index(&root);
    let count = |sql: &str| -> i64 {
        Connection::open(root.join(".callmap/index.db"))
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        count("SELECT count(*) FROM symbols WHERE name='main' AND kind=1"),
        3
    );
    assert_eq!(count("SELECT count(*) FROM edges e JOIN symbols s ON s.id=e.src JOIN symbols d ON d.id=e.dst
      WHERE e.kind=1 AND s.file=d.file AND ((s.name='main' AND d.name='run') OR (s.name='run' AND d.name='helper'))"),4);
    let linked =
        "SELECT count(*) FROM edges e JOIN symbols s ON s.id=e.src JOIN symbols d ON d.id=e.dst
      WHERE s.name='client' AND d.name='run' AND d.flags & 2 != 0";
    assert_eq!(count(linked), 0);
    std::fs::remove_file(root.join("b/app.c")).unwrap();
    index(&root);
    assert_eq!(count(linked), 1);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn same_basename_does_not_merge_private_types_or_global_definitions() {
    let root = copy_fixture("devices", "separate-types");
    for dir in ["alpha", "beta"] {
        std::fs::create_dir(root.join(dir)).unwrap();
        let code = format!(
            r#"
typedef struct status {{ int code; }} Status;
enum outcome {{ OK, FAIL }};
#define GET(s) ((s)->code)
int counter=0;
int read_{dir}(Status *s) {{ return GET(s) + counter + OK; }}
"#
        );
        std::fs::write(root.join(dir).join("lib.c"), code).unwrap();
    }
    std::fs::write(
        root.join("shared.c"),
        "extern int counter; int current(void) {return counter;}",
    )
    .unwrap();
    index(&root);
    let count = |sql: &str| -> i64 {
        Connection::open(root.join(".callmap/index.db"))
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    };
    for name in [
        "status", "Status", "code", "OK", "FAIL", "outcome", "GET", "counter",
    ] {
        assert_eq!(
            count(&format!(
                "SELECT count(*) FROM symbols WHERE name='{name}' AND flags & 2!=0"
            )),
            2,
            "{name}"
        );
    }
    assert_eq!(
        count(
            "SELECT count(*) FROM symbols f JOIN symbols t ON f.parent=t.id
        WHERE f.name='code' AND t.name='status' AND f.file=t.file"
        ),
        2
    );
    assert_eq!(count("SELECT count(*) FROM edges e JOIN symbols src ON e.src=src.id JOIN symbols dst ON e.dst=dst.id
        WHERE src.name IN ('read_alpha','read_beta') AND dst.name IN ('code','counter','GET','OK') AND src.file!=dst.file"),0);
    let linked="SELECT count(*) FROM edges e JOIN symbols src ON e.src=src.id JOIN symbols dst ON e.dst=dst.id
        WHERE src.name='current' AND dst.name='counter' AND dst.flags & 2!=0";
    assert_eq!(count(linked), 0);
    std::fs::remove_file(root.join("alpha/lib.c")).unwrap();
    index(&root);
    assert_eq!(count(linked), 1);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn writes_to_arrays_pointers_and_unevaluated_expressions() {
    let root = copy_fixture("devices", "subscript");
    std::fs::write(
        root.join("state.c"),
        r#"
struct state { int *ptr, vals[4], count; };
int other(void);
int change(struct state *s, int i) {
    s->ptr[i]=1;
    s->vals[i]=1;
    ++s->ptr[i];
    ++s->vals[i];
    *s->ptr=1;
    int size=sizeof(s->count++) + sizeof(other());
    return size + sizeof(int[i++]);
}
"#,
    )
    .unwrap();
    index(&root);
    let db = Connection::open(root.join(".callmap/index.db")).unwrap();
    let refs = |name: &str| -> Vec<(i64, u16)> {
        db.prepare(
            "SELECT o.line,o.role FROM occurrences o JOIN symbols t ON t.id=o.container
            JOIN symbols s ON s.id=o.symbol WHERE t.name='change' AND s.name=?1 ORDER BY o.line",
        )
        .unwrap()
        .query_map([name], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    assert_eq!(refs("ptr"), [(5, 8), (7, 8), (9, 8)]);
    assert_eq!(refs("vals"), [(6, 16), (8, 24)]);
    assert!(refs("count").is_empty());
    assert!(refs("other").is_empty());
    assert_eq!(refs("i").last(), Some(&(11, 24)));
    drop(db);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn missing_header_is_retried_when_created() {
    let root = copy_fixture("devices", "missing");
    std::fs::write(
        root.join("new.c"),
        "#include \"generated.h\"\nint start(void) {return GENERATED;}\n",
    )
    .unwrap();
    index(&root);
    let errors = || {
        let db = Connection::open(root.join(".callmap/index.db")).unwrap();
        db.query_row(
            "SELECT errors,problem,problem_line FROM units WHERE file LIKE '%new.c'",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .unwrap()
    };
    let (n, what, line) = errors();
    assert!(n > 0 && what.unwrap().contains("generated.h"));
    assert_eq!(line, Some(1));
    std::fs::write(root.join("generated.h"), "#define GENERATED 1\n").unwrap();
    index(&root);
    assert_eq!(errors(), (0, None, None));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn read_only_queries_resolve_names_and_explain_pointer_hops() {
    let root = copy_fixture("devices", "cli");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_callmap"))
            .args(args)
            .arg(&root)
            .arg("--json")
            .env("LIBCLANG_PATH", root.join("absent"))
            .output()
            .unwrap()
    };
    let read = |args: &[&str]| -> serde_json::Value {
        let out = run(args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let out = run(&["inspect", "main"]);
    assert!(!out.status.success());
    assert!(!root.join(".callmap").exists());
    for d in ["one", "two"] {
        std::fs::create_dir(root.join(d)).unwrap();
        std::fs::write(root.join(d).join("ops.c"), "static void init(void){}").unwrap();
    }
    index(&root);
    let out = run(&["inspect", "init"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("one/ops.c") && err.contains("two/ops.c"));
    let hit = read(&["inspect", "init@one/ops.c"]);
    assert_eq!(hit["symbol"]["path"], "one/ops.c");
    let id = format!("#{}", hit["symbol"]["id"]);
    assert_eq!(read(&["inspect", &id]), hit);
    assert_eq!(read(&["doctor"])["broken"], 0);
    assert_eq!(
        read(&["search", "device.refs", "--kind", "field"])[0]["name"],
        "refs"
    );
    let impact = read(&["impact", "device->refs", "--depth", "1"]);
    assert_eq!(impact["rows"][0]["sym"]["name"], "device_open");
    assert_eq!(
        read(&["path", "main", "on_event"])["routes"],
        serde_json::json!([])
    );
    let indirect = read(&["path", "main", "on_event", "--indirect"]);
    let dispatch = &indirect["routes"][0][1];
    assert_eq!(dispatch["sym"]["name"], "dispatch");
    assert_eq!(dispatch["via"]["name"], "handler");
    assert_eq!(dispatch["evidence"][1]["value"]["name"], "on_event");
    assert_eq!(
        read(&[
            "path",
            "main",
            "on_event",
            "--indirect",
            "--avoid",
            "dispatch"
        ])["routes"],
        serde_json::json!([])
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn traces_specific_field_accesses_to_their_source_lines() {
    let root = copy_fixture("devices", "access");
    std::fs::write(
        root.join("states.c"),
        r#"struct task { int state; };
int count;
void writer(struct task *p) {
    count = p->state;
    p->state = 2;
}
int observe(struct task *p) { return p->state; }
void inc(struct task *p) { p->state++; }
int *escape(struct task *p) { count = p->state; return &p->state; }
void start(struct task *p) { writer(p); inc(p); observe(p); escape(p); }
"#,
    )
    .unwrap();
    index(&root);
    let read = |args: &[&str]| -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_callmap"))
            .args(args)
            .arg(&root)
            .arg("--json")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    for (mode, expected) in [
        ("read-only", vec!["observe"]),
        ("write", vec!["inc", "writer"]),
        ("read", vec!["escape", "inc", "observe", "writer"]),
        ("update", vec!["inc"]),
        ("address", vec!["escape"]),
    ] {
        let result = read(&["impact", "task.state", "--depth", "1", "--access", mode]);
        let names: Vec<_> = result["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["sym"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, expected, "{mode}");
    }
    let report = read(&["impact", "task.state", "--access", "write"]);
    assert_eq!(report["rows"][1]["site"]["line"], 5);
    assert_eq!(report["total"], 3);
    let path = read(&[
        "path",
        "start",
        "task->state",
        "--access",
        "write",
        "--avoid",
        "inc",
    ]);
    let route = &path["routes"][0];
    assert_eq!(route[1]["line"], 5);
    assert_eq!(route[1]["access"], 16);
    assert_eq!(route[1]["path"], "states.c");
    assert_eq!(route[2]["sym"]["name"], "state");
    assert_eq!(
        read(&["path", "writer", "count", "--access", "write"])["routes"][0][0]["line"],
        4
    );
    assert_eq!(
        read(&["path", "writer", "task.state", "--access", "read-only"])["routes"],
        serde_json::json!([])
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn constant_dispatch_indices_exclude_unrelated_functions() {
    let root = copy_fixture("devices", "tables");
    std::fs::write(
        root.join("tables.c"),
        r#"typedef void (*action)(void);
enum { CMD_END = 2 };
void begin(void){}
void end(void){}
static const action actions[] = {
    begin,
    [CMD_END] = end,
    begin,
};
struct item { action fire; };
static const struct item items[] = { {begin}, {end} };
static const struct item other[] = { {end} };
static action writable[] = { begin, end };
void fixed(void) { actions[CMD_END](); }
void after(void) { actions[1 + CMD_END](); }
void empty_slot(void) { if (actions[1]) actions[1](); }
void dynamic(int n) { actions[n](); }
void item_call(void) { items[0].fire(); }
void other_call(void) { other[0].fire(); }
void pick(int n) { items[n].fire(); }
void mutable(void) { writable[1](); }
void local(void) { const action v[] = {begin, end}; v[0](); }
"#,
    )
    .unwrap();
    index(&root);
    let path = |from: &str, to: &str| -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_callmap"))
            .args(["path", from, to, "--indirect", "--json"])
            .arg(&root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    for (name, begin, end) in [
        ("fixed", false, true),
        ("after", true, false),
        ("empty_slot", false, false),
        ("dynamic", true, true),
        ("item_call", true, false),
        ("other_call", false, true),
        ("pick", true, true),
        ("mutable", true, true),
        ("local", true, false),
    ] {
        for (target, exists) in [("begin", begin), ("end", end)] {
            let result = path(name, target);
            assert_eq!(
                result["routes"][0].is_array(),
                exists,
                "{name} -> {target}: {result}"
            );
        }
    }
    let fixed = path("fixed", "end");
    assert_eq!(fixed["routes"][0][0]["element"], 2);
    assert_eq!(fixed["routes"][0][0]["evidence"][0]["line"], 7);
    let after = path("after", "begin");
    assert_eq!(after["routes"][0][0]["evidence"][0]["line"], 8);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_edit_reuses_unchanged_sites_and_drops_removed_calls() {
    let root = copy_fixture("devices", "site-delta");
    let path = root.join("extra.c");
    let base =
        "#define AGAIN(f) f(); f()\nvoid keep(void) {}\nvoid steady(void) { AGAIN(keep); }\n";
    let change = |body: &str| {
        std::fs::write(&path, format!("{base}{body}\n")).unwrap();
        index(&root);
    };
    let sites = || {
        let conn = Connection::open(root.join(".callmap/index.db")).unwrap();
        conn.prepare(
            "SELECT o.rowid FROM occurrences o JOIN symbols s ON s.id=o.container
             WHERE s.name='steady' AND o.role & 4!=0 ORDER BY o.rowid",
        )
        .unwrap()
        .query_map([], |r| r.get::<_, i64>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
    };
    let cb = |name: &str| edges(&root).contains(&("changing".into(), CALL, name.into()));
    change("void changing(void) { keep(); }");
    let old = sites();
    assert_eq!(old.len(), 2);
    assert!(cb("keep"));
    change("void changing(void) { steady(); }");
    assert_eq!(sites(), old);
    assert!(!cb("keep"));
    assert!(cb("steady"));
    change("");
    assert_eq!(sites(), old);
    assert!(!cb("steady"));
    std::fs::remove_file(path).unwrap();
    index(&root);
    assert!(sites().is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn resolves_relative_build_directories_and_skips_empty_commands() {
    let root = copy_fixture("devices", "relative-compdb");
    let build = root.join("build");
    std::fs::create_dir(&build).unwrap();
    std::fs::write(
        build.join("compile_commands.json"),
        r#"[
            {"file":"test.c","directory":"..","arguments":[]},
            {"file":"test.c","directory":"..","arguments":["cc","-DFLAG","-c","test.c"]},
            {"file":"test.c","directory":"..","command":"cc -c test.c"}
        ]"#,
    )
    .unwrap();
    std::fs::write(
        root.join("test.c"),
        "#ifdef FLAG\nvoid chosen(void) {}\nvoid entry(void) { chosen(); }\n#endif\n",
    )
    .unwrap();
    index(&root);
    assert!(edges(&root).contains(&("entry".into(), CALL, "chosen".into())));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn deleted_symbols_do_not_redirect_saved_paths() {
    let root = copy_fixture("devices", "saved-ids");
    index(&root);
    let file = root.join("recent.c");
    let change = |text: &str| {
        std::fs::write(&file, text).unwrap();
        index(&root);
    };
    let last = || {
        Connection::open(root.join(".callmap/index.db"))
            .unwrap()
            .query_row(
                "SELECT id, name FROM symbols ORDER BY id DESC LIMIT 1",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .unwrap()
    };
    change("void original(void) {}\n");
    let (id, name) = last();
    assert_eq!(name, "original");
    change("\n");
    change("void unrelated(void) {}\n");
    let (new_id, name) = last();
    assert_eq!(name, "unrelated");
    assert_ne!(id, new_id);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn upgrading_keeps_bookmarks_and_refuses_to_overwrite_a_newer_index() {
    let root = copy_fixture("devices", "upgrade");
    index(&root);
    let db = root.join(".callmap/index.db");
    let identity = || {
        Connection::open(&db)
            .unwrap()
            .query_row(
                "SELECT value,id FROM meta,symbols WHERE key='generation' AND name='main'",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap()
    };
    let old = identity();
    let calls = edges(&root);
    let version = |n: i64| {
        Connection::open(&db)
            .unwrap()
            .pragma_update(None, "user_version", n)
            .unwrap()
    };
    version(11);
    index(&root);
    assert_eq!(old, identity());
    assert_eq!(calls, edges(&root));
    version(12);
    Connection::open(&db)
        .unwrap()
        .execute("DROP TABLE receiver_args", [])
        .unwrap();
    index(&root);
    assert_eq!(old, identity());
    assert_eq!(calls, edges(&root));
    version(13);
    index(&root);
    assert_eq!(old, identity());
    assert_eq!(calls, edges(&root));
    version(999);
    let result = Command::new(env!("CARGO_BIN_EXE_callmap"))
        .arg("index")
        .arg(&root)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(old, identity());
    assert_eq!(calls, edges(&root));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn refresh_keeps_unnamed_callback_slots_at_their_prototype() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db = root.join(".callmap/index.db");
    let file = root.join("caller.c");
    let source =
        "void install(void (*)(void));\nvoid run(void) {}\nvoid enter(void) { install(run); }\n";
    std::fs::write(&file, source).unwrap();
    std::fs::write(root.join("other.c"), "void other(void) {}\n").unwrap();
    let check = |line: i64| {
        index(root);
        let conn = Connection::open(&db).unwrap();
        let slot = conn
            .query_row(
                "SELECT s.id, s.line, s.file=p.file, s.start=p.start FROM symbols s
             JOIN symbols p ON p.id=s.parent WHERE s.kind=10 AND p.name='install'",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, bool>(2)?,
                        row.get::<_, bool>(3)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!((slot.1, slot.2, slot.3), (line, true, true));
        slot.0
    };
    let id = check(1);
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "UPDATE symbols SET file=NULL,line=NULL,start=NULL WHERE kind=10;
             UPDATE symbols SET flags=flags & ~2 WHERE name='enter';
             PRAGMA user_version=15;",
        )
        .unwrap();
    }
    assert_eq!(id, check(1));
    assert_eq!(
        Connection::open(&db)
            .unwrap()
            .query_row(
                "SELECT flags & 2 FROM symbols WHERE name='enter'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    std::fs::write(&file, format!("\n\n{source}")).unwrap();
    assert_eq!(id, check(3));
}

#[test]
fn upgrade_refreshes_only_units_with_pointer_calls_and_keeps_saved_ids() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join("other.c"), "void other(void) {}\n").unwrap();
    std::fs::write(
        root.join("api.c"),
        r#"void end(void) {}
static void (*handler)(void) = end;
void sometimes(int n) { if (n) handler(); }
void always(void) { handler(); }
void start(int n) { sometimes(n); always(); }
"#,
    )
    .unwrap();
    index(root);
    let db = root.join(".callmap/index.db");
    let identity = || {
        Connection::open(&db)
            .unwrap()
            .query_row("SELECT id FROM symbols WHERE name='start'", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    let saved = identity();
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "UPDATE occurrences SET role=role & ~1024 WHERE role & 4 != 0;
             UPDATE edges SET roles=roles & ~1024 WHERE kind=2;
             PRAGMA user_version=14;",
        )
        .unwrap();
    }
    let run = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_callmap"))
            .args(args)
            .arg("--json")
            .arg(root)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };
    let refresh = run(&["index"]);
    assert_eq!(refresh["parsed"], 1);
    assert_eq!(refresh["units"], 2);
    assert_eq!(saved, identity());
    assert_eq!(run(&["index"])["parsed"], 0);
    let routes = run(&["path", "start", "end", "--indirect", "--limit", "10"]);
    assert_eq!(routes["routes"][0][1]["sym"]["name"], "always");
    assert_eq!(routes["routes"][1][1]["sym"]["name"], "sometimes");
}

#[test]
fn pointer_sites_keep_their_table_index_and_assignment() {
    let root = copy_fixture("sites", "sites");
    index(&root);
    let path = |caller: &str, target: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_callmap"))
            .args(["path", caller, target, "--exact", "--indirect", "--json"])
            .arg(&root)
            .output()
            .unwrap();
        assert!(result.status.success());
        let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        data["routes"][0][0].clone()
    };
    for (name, first, second) in [("repeat", 8, 10), ("repeat_table", 13, 15)] {
        let matched = path(name, "receive");
        assert_eq!(matched["line"], first);
        assert_eq!(matched["element"], 0);
        let choices = matched["bindings"].as_array().unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0]["element"], 2);
        assert_eq!(choices[0]["line"], second);
        assert_eq!(choices[0]["receiver"], matched["receiver"]);
        assert_eq!(choices[0]["via"], matched["via"]);
        let other = path(name, "discard");
        assert_eq!(other["line"], first + 1);
        assert!(other.get("bindings").is_none());
    }
    let aliases = path("aliases", "receive");
    assert_eq!(aliases["evidence"][0]["line"], 27);
    assert_eq!(aliases["bindings"][0]["line"], 32);
    assert_eq!(aliases["bindings"][0]["evidence"][0]["line"], 31);
    let mixed = path("mixed", "receive");
    assert!(mixed["via"].is_null());
    assert_eq!(mixed["bindings"][0]["via"]["name"], "table");
    let both = path("both", "receive");
    assert_ne!(both["via"]["id"], both["bindings"][0]["via"]["id"]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn extra_routes_keep_the_first_five_and_stop_at_ten() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut fixture = String::from("void goal(void) {}\n");
    for i in 0..11 {
        fixture.push_str(&format!("void step{i}(void) {{ goal(); }}\n"));
    }
    fixture.push_str("void start(void) {\n");
    for i in 0..11 {
        fixture.push_str(&format!("    step{i}();\n"));
    }
    fixture.push_str("}\n");
    std::fs::write(root.join("routes.c"), fixture).unwrap();
    index(root);
    let request = |n: &str| {
        Command::new(env!("CARGO_BIN_EXE_callmap"))
            .args(["path", "start", "goal", "--limit", n, "--json"])
            .arg(root)
            .output()
            .unwrap()
    };
    let paths = |n: &str| {
        let result = request(n);
        assert!(result.status.success());
        let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        data["routes"].as_array().unwrap().clone()
    };
    let short = paths("5");
    let long = paths("10");
    assert_eq!(long.len(), 10);
    assert_eq!(short, long[..5]);
    let unique: BTreeSet<_> = long
        .iter()
        .map(|p| p[1]["sym"]["id"].as_i64().unwrap())
        .collect();
    assert_eq!(unique.len(), 10);
    assert!(!request("11").status.success());
}

#[test]
fn exact_paths_preserve_recursion_and_validate_the_callback_chain() {
    let root = copy_fixture("dispatch", "exact");
    std::fs::write(
        root.join("recur.c"),
        "void leaf(void) {}\nvoid recur(int n) { if (n) recur(n - 1); else leaf(); }\n",
    )
    .unwrap();
    index(&root);
    let query = |from: &str, to: &str, via: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_callmap"));
        command.args(["path", from, to, "--indirect", "--exact", "--json"]);
        for name in via {
            command.args(["--via", name]);
        }
        let result = command.arg(&root).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };
    assert_eq!(query("nested", "tick", &[])["mismatch"]["at"], 0);
    assert_eq!(
        query("nested", "tick", &["direct"])["routes"][0][1]["sym"]["name"],
        "direct"
    );
    let valid = query("forwarded", "wake", &["forward", "invoke"]);
    assert_eq!(
        valid["routes"][0][2]["evidence"].as_array().unwrap().len(),
        2
    );
    let invalid = query("first", "stop", &["invoke"]);
    assert_eq!(invalid["routes"], serde_json::json!([]));
    assert_eq!(
        invalid["mismatch"],
        serde_json::json!({"at":0, "from":"first", "to":"invoke"})
    );
    assert_eq!(
        query("recur", "recur", &[])["routes"][0]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        query("recur", "leaf", &["recur"; 126])["routes"][0]
            .as_array()
            .unwrap()
            .len(),
        128
    );
    assert_eq!(query("leaf", "leaf", &[])["mismatch"]["at"], 0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn callback_paths_follow_arguments_from_the_same_caller() {
    let root = copy_fixture("devices", "callback-context");
    std::fs::write(
        root.join("context.c"),
        r#"typedef void (*cb)(void);
void red(void) {}
void blue(void) {}
void invoke(cb fn) { fn(); }
void start(void) { invoke(red); }
void other(void) { invoke(blue); }
void both(void) { start(); other(); }
void many(void) {
    invoke(red);
    invoke(blue);
}
void forward(cb fn) { invoke(fn); }
void ferry(void) { forward(red); }
void second(void) { forward(blue); }
void relay(void) { ferry(); second(); }
void assign(cb fn) { fn = blue; fn(); }
void overwritten(void) { assign(red); }
void indirect(cb fn) { cb copy = fn; copy(); }
void left_alias(void) { indirect(red); }
void right_alias(void) { indirect(blue); }
void send(cb fn) { cb copy = fn; invoke(copy); }
void left_copy(void) { send(red); }
void right_copy(void) { send(blue); }
void maybe(cb fn, int flag) { if (flag) fn = blue; fn(); }
void conditional(int flag) { maybe(red, flag); }
void sequence(void) {
    cb fn = red;
    fn();
    fn = &blue;
    fn();
}
void several(void) {
    invoke(blue);
    invoke(red);
    invoke(blue);
}
"#,
    )
    .unwrap();
    index(&root);
    let query = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_callmap"))
            .args(args)
            .args(["--indirect", "--json"])
            .arg(&root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let routes = |from: &str| {
        query(&["path", from, "blue", "--limit", "5"])["routes"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert!(routes("start").is_empty());
    assert!(routes("ferry").is_empty());
    assert!(routes("left_alias").is_empty());
    assert!(routes("left_copy").is_empty());
    let paths = routes("right_alias");
    assert_eq!(paths[0][1]["evidence"][0]["line"], 18);
    assert_eq!(paths[0][1]["evidence"][1]["line"], 20);
    let paths = routes("right_copy");
    assert_eq!(paths[0][2]["evidence"][0]["line"], 21);
    assert_eq!(paths[0][2]["evidence"][1]["line"], 21);
    assert_eq!(paths[0][2]["evidence"][2]["line"], 23);
    let paths = routes("both");
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0][1]["sym"]["name"], "other");
    assert_eq!(paths[0][2]["evidence"][0]["line"], 6);
    let paths = routes("several");
    let alternatives = paths[0][1]["bindings"].as_array().unwrap();
    assert_eq!(alternatives.len(), 1);
    assert_eq!(alternatives[0]["at"], 0);
    assert_eq!(alternatives[0]["line"], 35);
    assert_eq!(alternatives[0]["evidence"][0]["line"], 35);
    let paths = routes("many");
    assert!(paths[0][1].get("bindings").is_none());
    assert_eq!(paths[0][0]["line"], 10);
    assert_eq!(paths[0][1]["evidence"][0]["line"], 10);
    let by_ferry = query(&[
        "path", "relay", "blue", "--via", "ferry", "--via", "forward",
    ]);
    assert!(by_ferry["routes"].as_array().unwrap().is_empty());
    let by_second = query(&[
        "path", "relay", "blue", "--via", "second", "--via", "forward",
    ]);
    assert_eq!(by_second["routes"][0][1]["sym"]["name"], "second");
    let paths = routes("relay");
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0][1]["sym"]["name"], "second");
    assert_eq!(paths[0][3]["evidence"][0]["line"], 12);
    assert_eq!(paths[0][3]["evidence"][1]["line"], 14);
    assert_eq!(routes("overwritten").len(), 1);
    let red = |name| query(&["path", name, "red"]);
    assert!(red("overwritten")["routes"].as_array().unwrap().is_empty());
    assert_eq!(routes("conditional").len(), 1);
    assert_eq!(red("conditional")["routes"][0][1]["sym"]["name"], "maybe");
    assert_eq!(routes("sequence")[0][0]["line"], 30);
    assert_eq!(red("sequence")["routes"][0][0]["line"], 28);
    let impact = query(&["impact", "blue", "--depth", "6"]);
    let rows = impact["rows"].as_array().unwrap();
    let names: BTreeSet<_> = rows
        .iter()
        .map(|r| r["sym"]["name"].as_str().unwrap())
        .collect();
    assert!(!names.contains("start") && !names.contains("ferry"));
    assert!(names.contains("other") && names.contains("second") && names.contains("relay"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn refresh_reuses_commands_and_invalidates_on_flags_and_file_changes() {
    let root = copy_fixture("devices", "command-cache");
    let database = root.join("compile_commands.json");
    let a = root.join("a.c");
    std::fs::write(&a, "#ifdef ON\nvoid active(void) {}\nvoid entry(void) { active(); }\n#else\nvoid off(void) {}\n#endif\n").unwrap();
    std::fs::write(root.join("b.c"), "int b;\n").unwrap();
    let db = |flag: &str, include_b: bool| {
        let mut entries = vec![
            serde_json::json!({"file":"a.c","directory":".","arguments":["cc",flag,"-c","a.c"]}),
        ];
        if include_b {
            entries.push(serde_json::json!({"file":"b.c","directory":".","command":"cc -c b.c"}));
        }
        std::fs::write(&database, serde_json::to_vec(&entries).unwrap()).unwrap();
    };
    let refresh = |parsed: usize| {
        let output = Command::new(env!("CARGO_BIN_EXE_callmap"))
            .arg("index")
            .arg(&root)
            .arg("--json")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let summary = serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap();
        assert_eq!(summary["parsed"], parsed, "{summary}");
        let conn = Connection::open(root.join(".callmap/index.db")).unwrap();
        for table in ["edges", "symbols", "units"] {
            let n: i64 = conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(summary[table], n, "{table}");
        }
        summary
    };
    db("-DON", true);
    refresh(2);
    assert!(!refresh(0)["changed"].as_bool().unwrap());
    let original = std::fs::read(&a).unwrap();
    std::fs::write(&a, "void replacement(void) {}\n").unwrap();
    refresh(1);
    std::fs::write(&a, &original).unwrap();
    refresh(1);
    assert!(edges(&root).contains(&("entry".into(), CALL, "active".into())));
    db("-UON", true);
    refresh(1);
    assert!(!edges(&root).contains(&("entry".into(), CALL, "active".into())));
    db("-UON", false);
    assert_eq!(refresh(0)["units"], 1);
    db("-DON", true);
    assert_eq!(refresh(2)["units"], 2);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn repeated_call_sites_break_ties_after_length_and_directness() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let file = root.join("rank.c");
    let code = r#"void leaf(void) {}
void rare(void) { leaf(); }
void twice(void) { leaf(); leaf(); }
void common(void) { leaf(); }
void (*pointer)(void) = leaf;
void indirect(void) { pointer(); }
void entry(void) {
    rare();
    twice();
    common();
    common();
    common();
    indirect(); indirect(); indirect(); indirect();
}
void short_route(void) { entry(); leaf(); }
void gated(int n) {
    twice();
    if (n) {
        common();
        common();
        common();
    }
    switch (n) {
    case 1: rare(); break;
    case 2: rare(); break;
    case 3: rare(); break;
    }
}
"#;
    std::fs::write(&file, code).unwrap();
    index(root);
    let paths = |from: &str, limit: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_callmap"))
            .args([
                "path",
                from,
                "leaf",
                "--indirect",
                "--limit",
                limit,
                "--json",
            ])
            .arg(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let data: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        data["routes"].as_array().unwrap().clone()
    };
    let routes = paths("entry", "5");
    let order: Vec<_> = routes
        .iter()
        .map(|p| p[1]["sym"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["common", "twice", "rare", "indirect"]);
    assert_eq!(paths("entry", "1")[0], routes[0]);
    assert_eq!(paths("short_route", "5")[0].as_array().unwrap().len(), 2);
    let gated = paths("gated", "5");
    assert_eq!(gated[0][1]["sym"]["name"], "twice");
    assert_eq!(gated.len(), 3);
    let entry = &routes[0][0];
    assert_eq!(entry["line"], 10);
    assert_eq!(entry["bindings"][0]["at"], 0);
    assert_eq!(entry["bindings"][0]["line"], 11);
    assert_eq!(entry["bindings"][1]["line"], 12);
    assert!(routes[1][1]["bindings"].is_null());
    std::fs::write(&file, code.replace("    common();\n", "")).unwrap();
    index(root);
    assert_eq!(paths("entry", "5")[0][1]["sym"]["name"], "twice");
}

#[test]
fn ordered_stops_restrict_every_alternative_even_for_field_updates() {
    let root = copy_fixture("devices", "ordered-stops");
    std::fs::write(
        root.join("routes.c"),
        r#"struct stats { int count; };
void record(struct stats *s) { s->count++; }
void left_route(struct stats *s) { record(s); }
void right_route(struct stats *s) { record(s); }
void middle(struct stats *s) { left_route(s); right_route(s); }
void enter(struct stats *s) { record(s); middle(s); }
"#,
    )
    .unwrap();
    index(&root);
    let routes = |args: &[&str]| {
        let res = Command::new(env!("CARGO_BIN_EXE_callmap"))
            .args([
                "path",
                "enter",
                "stats.count",
                "--access",
                "update",
                "--limit",
                "5",
                "--json",
            ])
            .args(args)
            .arg(&root)
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "{}",
            String::from_utf8_lossy(&res.stderr)
        );
        let data: serde_json::Value = serde_json::from_slice(&res.stdout).unwrap();
        data["routes"].as_array().unwrap().clone()
    };
    assert_eq!(routes(&[])[0].as_array().unwrap().len(), 3);
    let via = routes(&["--via", "middle", "--via", "record"]);
    assert_eq!(via.len(), 2);
    for path in &via {
        assert_eq!(path[1]["sym"]["name"], "middle");
        assert_eq!(path[3]["sym"]["name"], "record");
        assert_eq!(path[3]["access"], 24);
    }
    assert!(routes(&["--via", "record", "--via", "middle"]).is_empty());
    let skip = routes(&["--via", "middle", "--avoid", "left_route"]);
    assert_eq!(skip.len(), 1);
    assert_eq!(skip[0][2]["sym"]["name"], "right_route");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn record_arguments_follow_the_call_site_across_units_and_edits() {
    let root = copy_fixture("dispatch", "receiver-args");
    std::fs::write(
        root.join("api.h"),
        r#"
typedef struct device { void (*handle)(void); } device;
void through(const device *);
void bounce(const device *);
void reset(const device *, const device *);
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("driver.c"),
        r#"#include "api.h"
void through(const device *ops) { ops->handle(); }
void bounce(const device *p) { const device *local = p; through(local); }
void reset(const device *p, const device *q) { p = q; p->handle(); }
"#,
    )
    .unwrap();
    let source = r#"#include "api.h"
static void read_byte(void) {}
static void send_byte(void) {}
static const device serial = {read_byte};
static const device remote = {send_byte};
void console(void) { bounce(&serial); }
void socket_entry(void) { bounce(&remote); }
void both(void) {
    through(&remote);
    through(&serial);
}
void ambiguous(const device *p, int flag) {
    through(&remote);
    through(flag ? &serial : p);
}
void unbound(const device *p) { through(p); }
void unstable(void) { reset(&serial,&remote); }
void shared(const device *a, const device *b) { a->handle(); b->handle(); }
void two(void) { shared(&remote,&serial); }
"#;
    std::fs::write(root.join("entry.c"), source).unwrap();
    index(&root);
    let query = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_callmap"))
            .args(args)
            .args(["--indirect", "--json"])
            .arg(&root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let paths = |from: &str, to: &str| {
        query(&["path", from, to])["routes"]
            .as_array()
            .unwrap()
            .clone()
    };
    for (source, target) in [
        ("console", "send_byte"),
        ("socket_entry", "read_byte"),
        ("disk_start", "stop"),
        ("net_start", "tick"),
        ("replaced", "tick"),
    ] {
        assert!(paths(source, target).is_empty(), "{source} -> {target}");
        let impact = query(&["impact", target, "--depth", "5"]);
        assert!(
            !impact["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["sym"]["name"] == source)
        );
    }
    let p = paths("console", "read_byte");
    assert_eq!(p[0][2]["receiver"]["name"], "serial");
    assert_eq!(p[0][2]["evidence"][0]["value"]["name"], "p");
    assert_eq!(p[0][2]["evidence"][1]["value"]["name"], "serial");
    assert_eq!(p[0][2]["evidence"][2]["value"]["name"], "read_byte");
    assert_eq!(paths("both", "read_byte")[0][0]["line"], 10);
    assert_eq!(paths("both", "send_byte")[0][0]["line"], 9);
    for src in ["ambiguous", "unbound", "two"] {
        assert!(!paths(src, "read_byte").is_empty(), "{src}");
        assert!(!paths(src, "send_byte").is_empty(), "{src}");
    }
    assert!(!paths("unstable", "send_byte").is_empty());
    std::fs::write(
        root.join("entry.c"),
        source.replace("bounce(&serial)", "bounce( &remote )"),
    )
    .unwrap();
    index(&root);
    assert!(paths("console", "read_byte").is_empty());
    assert_eq!(
        paths("console", "send_byte")[0][2]["receiver"]["name"],
        "remote"
    );
    let _ = std::fs::remove_dir_all(root);
}
