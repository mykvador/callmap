use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OpenFlags, params};

use crate::extract::{NONE, TuFacts};
use crate::model::{EdgeKind, Kind, flag};

pub type Result<T> = rusqlite::Result<T>;

const SCHEMA_VERSION: i64 = 3;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS files (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    mtime INTEGER NOT NULL DEFAULT 0,
    size INTEGER NOT NULL DEFAULT 0,
    owner INTEGER,
    shared INTEGER
);
CREATE TABLE IF NOT EXISTS units (
    id INTEGER PRIMARY KEY,
    file TEXT NOT NULL,
    args TEXT NOT NULL,
    errors INTEGER NOT NULL DEFAULT 0,
    UNIQUE (file, args)
);
CREATE TABLE IF NOT EXISTS unit_deps (
    unit INTEGER NOT NULL,
    file INTEGER NOT NULL,
    PRIMARY KEY (unit, file)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS symbols (
    id INTEGER PRIMARY KEY,
    usr TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    kind INTEGER NOT NULL,
    parent INTEGER,
    flags INTEGER NOT NULL DEFAULT 0,
    type TEXT NOT NULL DEFAULT '',
    file INTEGER,
    line INTEGER,
    col INTEGER
);
CREATE INDEX IF NOT EXISTS symbols_parent ON symbols (parent);
CREATE INDEX IF NOT EXISTS symbols_file ON symbols (file);
CREATE INDEX IF NOT EXISTS symbols_name ON symbols (name);
CREATE TABLE IF NOT EXISTS occurrences (
    unit INTEGER NOT NULL,
    file INTEGER NOT NULL,
    start INTEGER NOT NULL,
    len INTEGER NOT NULL,
    line INTEGER NOT NULL,
    symbol INTEGER NOT NULL,
    role INTEGER NOT NULL,
    container INTEGER
);
CREATE INDEX IF NOT EXISTS occurrences_file ON occurrences (file, start);
CREATE INDEX IF NOT EXISTS occurrences_symbol ON occurrences (symbol, container);
CREATE INDEX IF NOT EXISTS occurrences_unit ON occurrences (unit);
CREATE TABLE IF NOT EXISTS assigns (
    unit INTEGER NOT NULL,
    file INTEGER NOT NULL,
    start INTEGER NOT NULL,
    line INTEGER NOT NULL,
    slot INTEGER NOT NULL,
    value INTEGER NOT NULL,
    container INTEGER
);
CREATE INDEX IF NOT EXISTS assigns_unit ON assigns (unit);
CREATE INDEX IF NOT EXISTS assigns_pair ON assigns (slot, value);
CREATE TABLE IF NOT EXISTS edges (
    src INTEGER NOT NULL,
    dst INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    roles INTEGER NOT NULL,
    n INTEGER NOT NULL,
    PRIMARY KEY (src, kind, dst)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS edges_dst ON edges (dst, kind);
";

pub fn open_rw(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = OFF;
         PRAGMA cache_size = -262144;
         PRAGMA temp_store = MEMORY;",
    )?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        conn.execute_batch(
            "DROP TABLE IF EXISTS meta; DROP TABLE IF EXISTS files; DROP TABLE IF EXISTS units;
             DROP TABLE IF EXISTS unit_deps; DROP TABLE IF EXISTS symbols;
             DROP TABLE IF EXISTS occurrences; DROP TABLE IF EXISTS assigns; DROP TABLE IF EXISTS edges;",
        )?;
        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    Ok(conn)
}

pub fn open_ro(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.execute_batch("PRAGMA cache_size = -65536; PRAGMA mmap_size = 1073741824;")?;
    Ok(conn)
}

/// Maps the per-unit numbering used by the extractor onto rows in the
/// database. Lives for a whole indexing run; one instance, one thread.
pub struct Writer<'c> {
    conn: &'c Connection,
    files: HashMap<String, i64>,
    paths: HashMap<i64, String>,
    symbols: HashMap<String, Stored>,
}

/// Where a symbol is shown, and how good a place that is: a definition beats
/// a declaration. Between equals the first in path order wins, so the answer
/// does not depend on which unit finished parsing first.
#[derive(Clone, Copy)]
struct Stored {
    id: i64,
    rank: u8,
    place: Option<(i64, u32, u32)>,
}

fn place_rank(defined: bool, placed: bool) -> u8 {
    match (defined, placed) {
        (true, true) => 2,
        (_, true) => 1,
        _ => 0,
    }
}

impl<'c> Writer<'c> {
    pub fn new(conn: &'c Connection) -> Result<Writer<'c>> {
        let mut files = HashMap::new();
        let mut paths = HashMap::new();
        let mut st = conn.prepare("SELECT path, id FROM files")?;
        for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
            let (p, id) = row?;
            paths.insert(id, p.clone());
            files.insert(p, id);
        }
        let mut symbols = HashMap::new();
        let mut st =
            conn.prepare("SELECT usr, id, flags & ?1 != 0, file, line, col FROM symbols")?;
        for row in st.query_map([flag::DEFINED], |r| {
            let file: Option<i64> = r.get(3)?;
            let place = match file {
                Some(f) => Some((f, r.get(4)?, r.get(5)?)),
                None => None,
            };
            Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, place))
        })? {
            let (usr, id, defined, place) = row?;
            let rank = place_rank(defined, place.is_some());
            symbols.insert(usr, Stored { id, rank, place });
        }
        Ok(Writer {
            conn,
            files,
            paths,
            symbols,
        })
    }

    pub fn file_id(&mut self, path: &str) -> Result<i64> {
        if let Some(&id) = self.files.get(path) {
            return Ok(id);
        }
        let (mtime, size) = stat(path);
        self.conn.execute(
            "INSERT INTO files (path, mtime, size) VALUES (?1, ?2, ?3)",
            params![path, mtime, size],
        )?;
        let id = self.conn.last_insert_rowid();
        self.files.insert(path.to_owned(), id);
        self.paths.insert(id, path.to_owned());
        Ok(id)
    }

    fn earlier(&self, a: Option<(i64, u32, u32)>, b: Option<(i64, u32, u32)>) -> bool {
        match (a, b) {
            (Some((fa, la, ca)), Some((fb, lb, cb))) => {
                (self.paths[&fa].as_str(), la, ca) < (self.paths[&fb].as_str(), lb, cb)
            }
            _ => false,
        }
    }

    pub fn write(&mut self, unit: i64, facts: &TuFacts) -> Result<()> {
        let mut paths = Vec::with_capacity(facts.paths.len());
        for p in &facts.paths {
            paths.push(self.file_id(p)?);
        }

        let mut ids = vec![0i64; facts.symbols.len()];
        let mut insert = self.conn.prepare_cached(
            "INSERT INTO symbols (usr, name, kind, parent, flags, type, file, line, col)
             VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?8)",
        )?;
        let mut update = self.conn.prepare_cached(
            "UPDATE symbols SET flags = ?2, type = ?3, file = ?4, line = ?5, col = ?6 WHERE id = ?1",
        )?;
        for (i, s) in facts.symbols.iter().enumerate() {
            let rank = place_rank(s.flags & flag::DEFINED != 0, s.place.is_some());
            let place = s.place.map(|(p, l, c)| (paths[p as usize], l, c));
            let (file, line, col) = match place {
                Some((f, l, c)) => (Some(f), Some(l), Some(c)),
                None => (None, None, None),
            };
            match self.symbols.get(&s.usr).copied() {
                Some(stored) => {
                    ids[i] = stored.id;
                    if rank > stored.rank
                        || (rank == stored.rank && self.earlier(place, stored.place))
                    {
                        update.execute(params![stored.id, s.flags, s.ty, file, line, col])?;
                        self.symbols.insert(
                            s.usr.clone(),
                            Stored {
                                id: stored.id,
                                rank,
                                place,
                            },
                        );
                    }
                }
                None => {
                    insert.execute(params![
                        s.usr,
                        s.name,
                        s.kind as u8,
                        s.flags,
                        s.ty,
                        file,
                        line,
                        col
                    ])?;
                    let id = self.conn.last_insert_rowid();
                    ids[i] = id;
                    self.symbols
                        .insert(s.usr.clone(), Stored { id, rank, place });
                }
            }
        }
        let mut parent = self
            .conn
            .prepare_cached("UPDATE symbols SET parent = ?2 WHERE id = ?1 AND parent IS NULL")?;
        for (i, s) in facts.symbols.iter().enumerate() {
            if s.parent != NONE {
                parent.execute(params![ids[i], ids[s.parent as usize]])?;
            }
        }

        let map = |x: u32| (x != NONE).then(|| ids[x as usize]);
        let mut occ = self.conn.prepare_cached(
            "INSERT INTO occurrences (unit, file, start, len, line, symbol, role, container)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        let mut asg = self.conn.prepare_cached(
            "INSERT INTO assigns (unit, file, start, line, slot, value, container)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        let mut own = self
            .conn
            .prepare_cached("UPDATE files SET owner = ?2, shared = ?3 WHERE id = ?1")?;
        for f in &facts.files {
            let file = paths[f.path as usize];
            own.execute(params![file, (!f.shared).then_some(unit), f.shared])?;
            for o in &f.occurrences {
                if o.symbol == NONE {
                    continue;
                }
                occ.execute(params![
                    unit,
                    file,
                    o.start,
                    o.len,
                    o.line,
                    ids[o.symbol as usize],
                    o.role,
                    map(o.container)
                ])?;
            }
            for a in &f.assigns {
                asg.execute(params![
                    unit,
                    file,
                    a.start,
                    a.line,
                    ids[a.slot as usize],
                    ids[a.value as usize],
                    map(a.container)
                ])?;
            }
        }

        let mut dep = self
            .conn
            .prepare_cached("INSERT OR IGNORE INTO unit_deps (unit, file) VALUES (?1, ?2)")?;
        for &d in &facts.deps {
            dep.execute(params![unit, paths[d as usize]])?;
        }
        self.conn.execute(
            "UPDATE units SET errors = ?2 WHERE id = ?1",
            params![unit, facts.errors as i64],
        )?;
        Ok(())
    }
}

pub fn stat(path: &str) -> (i64, i64) {
    match std::fs::metadata(path) {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos() as i64);
            (mtime, m.len() as i64)
        }
        Err(_) => (-1, -1),
    }
}

/// Collapse occurrences and assignments into the edge table the UI walks.
/// Cheap enough to redo from scratch after every run.
pub fn rebuild_edges(conn: &Connection) -> Result<usize> {
    let mut kinds: HashMap<i64, Kind> = HashMap::new();
    let mut parents: HashMap<i64, i64> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT id, kind, parent FROM symbols")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            kinds.insert(id, Kind::from_u8(r.get(1)?));
            if let Some(p) = r.get::<_, Option<i64>>(2)? {
                parents.insert(id, p);
            }
        }
    }

    // Files without an owner are walked by every unit that includes them, so
    // the same reference can be stored once per unit.
    let shared: HashSet<i64> = conn
        .prepare("SELECT id FROM files WHERE shared = 1")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_>>()?;
    let mut seen: HashSet<(i64, i64, i64, u16)> = HashSet::new();

    let mut edges: HashMap<(i64, i64, EdgeKind), (u16, u32)> = HashMap::new();
    {
        let mut st = conn.prepare(
            "SELECT container, symbol, role, file, start FROM occurrences WHERE container IS NOT NULL",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let src: i64 = r.get(0)?;
            let dst: i64 = r.get(1)?;
            let role: u16 = r.get(2)?;
            let file: i64 = r.get(3)?;
            if shared.contains(&file) && !seen.insert((file, r.get(4)?, dst, role)) {
                continue;
            }
            let Some(&kind) = kinds.get(&dst) else {
                continue;
            };
            // Parameters and locals are private to their function; only
            // calls through them say anything about the program's shape.
            if matches!(kind, Kind::Param | Kind::Local) && role & crate::model::role::CALL == 0 {
                continue;
            }
            if src == dst || parents.get(&dst) == Some(&src) && kind == Kind::Param {
                continue;
            }
            if let Some(k) = EdgeKind::classify(role, kind) {
                let e = edges.entry((src, dst, k)).or_default();
                e.0 |= role;
                e.1 += 1;
            }
        }
        let mut st = conn.prepare("SELECT slot, value, file, start FROM assigns")?;
        let mut rows = st.query([])?;
        let mut seen: HashSet<(i64, i64, i64, i64)> = HashSet::new();
        while let Some(r) = rows.next()? {
            let file: i64 = r.get(2)?;
            if shared.contains(&file) && !seen.insert((file, r.get(3)?, r.get(0)?, r.get(1)?)) {
                continue;
            }
            let e = edges
                .entry((r.get(0)?, r.get(1)?, EdgeKind::Holds))
                .or_default();
            e.1 += 1;
        }
    }

    conn.execute("DELETE FROM edges", [])?;
    let mut ins =
        conn.prepare("INSERT INTO edges (src, dst, kind, roles, n) VALUES (?1, ?2, ?3, ?4, ?5)")?;
    for ((src, dst, kind), (roles, n)) in &edges {
        ins.execute(params![src, dst, *kind as u8, roles, n])?;
    }
    Ok(edges.len())
}

/// Drop symbols nothing points at any more, e.g. after a file was edited.
pub fn collect_garbage(conn: &Connection) -> Result<usize> {
    // A struct survives while one of its fields does, so peel layer by layer.
    // A source file nobody includes is never referenced, only a container.
    let mut total = 0;
    loop {
        let n = conn.execute(
            "DELETE FROM symbols WHERE
                 id NOT IN (SELECT symbol FROM occurrences)
             AND id NOT IN (SELECT container FROM occurrences WHERE container IS NOT NULL)
             AND id NOT IN (SELECT slot FROM assigns)
             AND id NOT IN (SELECT value FROM assigns)
             AND id NOT IN (SELECT parent FROM symbols WHERE parent IS NOT NULL)",
            [],
        )?;
        if n == 0 {
            return Ok(total);
        }
        total += n;
    }
}
