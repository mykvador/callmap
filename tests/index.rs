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

/// (from, kind, to) by name, with the file of static functions spelled out
/// so the two helpers stay apart.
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
