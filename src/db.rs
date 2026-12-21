use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use crate::extract::{Claims, NONE, TuFacts, preferred_name};
use crate::model::{EdgeKind, Kind, flag, role};

mod occurrences;
use occurrences::{Occurrences, Site};

pub type Result<T> = rusqlite::Result<T>;

const SCHEMA_VERSION: i64 = 16;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS files (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    mtime INTEGER NOT NULL DEFAULT 0,
    size INTEGER NOT NULL DEFAULT 0,
    owner INTEGER,
    refs INTEGER NOT NULL DEFAULT 0,
    shared INTEGER
);
CREATE TABLE IF NOT EXISTS units (
    id INTEGER PRIMARY KEY,
    file TEXT NOT NULL,
    args TEXT NOT NULL,
    errors INTEGER NOT NULL DEFAULT 0,
    failed INTEGER NOT NULL DEFAULT 0,
    problem TEXT,
    problem_file TEXT,
    problem_line INTEGER,
    UNIQUE (file, args)
);
CREATE TABLE IF NOT EXISTS unit_deps (
    unit INTEGER NOT NULL,
    file INTEGER NOT NULL,
    reached INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (unit, file)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS symbols (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    usr TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    kind INTEGER NOT NULL,
    parent INTEGER,
    flags INTEGER NOT NULL DEFAULT 0,
    type TEXT NOT NULL DEFAULT '',
    file INTEGER,
    line INTEGER,
    start INTEGER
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
    receiver INTEGER,
    element INTEGER,
    container INTEGER
);
CREATE INDEX IF NOT EXISTS declarations ON occurrences(symbol,file,unit,start,line,role) WHERE role & 3 != 0;
CREATE INDEX IF NOT EXISTS call_sites ON occurrences(container,symbol,file,start) WHERE role & 4 != 0;
CREATE INDEX IF NOT EXISTS occurrences_file ON occurrences (file, start);
CREATE INDEX IF NOT EXISTS occurrences_symbol ON occurrences (symbol, container);
CREATE INDEX IF NOT EXISTS occurrences_container ON occurrences(container);
CREATE INDEX IF NOT EXISTS deps_file ON unit_deps(file);
CREATE INDEX IF NOT EXISTS files_owner ON files(owner);
CREATE INDEX IF NOT EXISTS occurrences_unit ON occurrences (unit);
CREATE TABLE IF NOT EXISTS assigns (
    unit INTEGER NOT NULL,
    file INTEGER NOT NULL,
    start INTEGER NOT NULL,
    line INTEGER NOT NULL,
    slot INTEGER NOT NULL,
    value INTEGER NOT NULL,
    element INTEGER,
    container INTEGER
);
CREATE INDEX IF NOT EXISTS assigns_value ON assigns(value);
CREATE INDEX IF NOT EXISTS assigns_unit ON assigns (unit);
CREATE INDEX IF NOT EXISTS assigns_owner ON assigns(slot, container);
CREATE INDEX IF NOT EXISTS assigns_pair ON assigns (slot, value);
CREATE TABLE IF NOT EXISTS receiver_args (
    unit INTEGER NOT NULL,
    file INTEGER NOT NULL,
    start INTEGER NOT NULL,
    line INTEGER NOT NULL,
    slot INTEGER NOT NULL,
    value INTEGER,
    container INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS receiver_args_unit ON receiver_args (unit);
CREATE INDEX IF NOT EXISTS receiver_args_slot ON receiver_args (slot, container);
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

pub fn open_rw(path: &Path) -> std::result::Result<Connection, Box<dyn std::error::Error>> {
    let mut conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = OFF;
         PRAGMA mmap_size = 1073741824;
         PRAGMA cache_size = -262144;
         PRAGMA temp_store = MEMORY;",
    )?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        return Err("the index was created by a newer version of callmap".into());
    }
    if version == 11 {
        tx.execute_batch(
            "DROP INDEX symbols_parent;
             DROP INDEX symbols_file;
             DROP INDEX symbols_name;
             ALTER TABLE symbols RENAME TO old_symbols;",
        )?;
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(
            "INSERT INTO symbols SELECT * FROM old_symbols;
             DROP TABLE old_symbols;",
        )?;
    } else if matches!(version, 12..=15) {
        tx.execute_batch(SCHEMA)?;
    } else if version != SCHEMA_VERSION {
        tx.execute_batch(
            "DROP TABLE IF EXISTS meta; DROP TABLE IF EXISTS files; DROP TABLE IF EXISTS units;
             DROP TABLE IF EXISTS unit_deps; DROP TABLE IF EXISTS symbols;
             DROP TABLE IF EXISTS occurrences; DROP TABLE IF EXISTS assigns; DROP TABLE IF EXISTS receiver_args; DROP TABLE IF EXISTS edges;",
        )?;
        tx.execute_batch(SCHEMA)?;
    }
    if matches!(version, 11..=13) {
        tx.execute("UPDATE files SET mtime=-2", [])?;
    } else if version == 14 {
        tx.execute(
            "UPDATE files SET mtime=-2 WHERE path IN (
                SELECT file FROM units WHERE id IN (
                    SELECT DISTINCT o.unit FROM occurrences o
                    JOIN symbols s ON s.id=o.symbol WHERE o.role & 4 != 0 AND s.kind<>?1
                )
            )",
            [Kind::Function as u8],
        )?;
    }
    if matches!(version, 14..=15) {
        place_symbols(&tx, true)?;
    }
    if version != SCHEMA_VERSION {
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    tx.commit()?;
    Ok(conn)
}

pub fn open_index(root: &Path) -> std::result::Result<Connection, String> {
    let path = root.join(".callmap/index.db");
    let db = open_ro(&path)
        .map_err(|_| format!("cannot open {}. Run callmap index first", path.display()))?;
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if version != SCHEMA_VERSION {
        return Err("this index needs a refresh. Run callmap index first".into());
    }
    Ok(db)
}

pub fn open_ro(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.execute_batch("PRAGMA cache_size = -65536; PRAGMA mmap_size = 1073741824;")?;
    Ok(conn)
}

pub struct Writer<'c> {
    conn: &'c Connection,
    files: HashMap<String, i64>,
    paths: HashMap<i64, String>,
    symbols: HashMap<String, Stored>,
}

#[derive(Clone, Copy)]
struct Stored {
    id: i64,
    rank: u8,
    place: Option<(i64, u32, u32)>,
    name: u64,
    external: bool,
}

fn name_hash(name: &str) -> u64 {
    let mut h = DefaultHasher::new();
    name.hash(&mut h);
    h.finish()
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
        let symbols = HashMap::new();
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

    pub fn write(&mut self, unit: i64, facts: &TuFacts, claims: &Claims) -> Result<()> {
        let mut paths = Vec::with_capacity(facts.paths.len());
        for p in &facts.paths {
            paths.push(self.file_id(p)?);
        }

        let mut ids = vec![0i64; facts.symbols.len()];
        let mut lookup = self.conn.prepare_cached(
            "SELECT id, flags, file, line, start, name FROM symbols WHERE usr=?1",
        )?;
        let mut insert = self.conn.prepare_cached(
            "INSERT INTO symbols (usr, name, kind, parent, flags, type, file, line, start)
             VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?8)",
        )?;
        let mut update = self.conn.prepare_cached(
            "UPDATE symbols SET flags = ?2 | (flags & ?7), type = ?3, file = ?4, line = ?5, start = ?6
             WHERE id = ?1",
        )?;
        let mut rename = self
            .conn
            .prepare_cached("UPDATE symbols SET name = ?2 WHERE id = ?1")?;
        for (i, s) in facts.symbols.iter().enumerate() {
            let rank = place_rank(s.flags & flag::DEFINED != 0, s.place.is_some());
            let place = s.place.map(|(p, l, c)| (paths[p as usize], l, c));
            let (file, line, start) = match place {
                Some((f, l, c)) => (Some(f), Some(l), Some(c)),
                None => (None, None, None),
            };
            let existing = match self.symbols.get(&s.usr) {
                Some(stored) => Some(*stored),
                None => lookup
                    .query_row([&s.usr], |r| {
                        let flags: u8 = r.get(1)?;
                        let place = match r.get::<_, Option<i64>>(2)? {
                            Some(file) => Some((file, r.get(3)?, r.get(4)?)),
                            None => None,
                        };
                        Ok(Stored {
                            id: r.get(0)?,
                            rank: place_rank(flags & flag::DEFINED != 0, place.is_some()),
                            place,
                            name: name_hash(&r.get::<_, String>(5)?),
                            external: flags & flag::EXTERNAL != 0,
                        })
                    })
                    .optional()?,
            };
            match existing {
                Some(mut stored) => {
                    ids[i] = stored.id;
                    if rank > stored.rank
                        || (rank == stored.rank && self.earlier(place, stored.place))
                    {
                        update.execute(params![
                            stored.id,
                            s.flags,
                            s.ty,
                            file,
                            line,
                            start,
                            flag::EXTERNAL
                        ])?;
                        stored.rank = rank;
                        stored.place = place;
                    }
                    if s.flags & flag::EXTERNAL != 0 && !stored.external {
                        self.conn.execute(
                            "UPDATE symbols SET flags = flags | ?2 WHERE id = ?1",
                            params![stored.id, flag::EXTERNAL],
                        )?;
                        stored.external = true;
                    }
                    if s.kind == Kind::Param && name_hash(&s.name) != stored.name {
                        let now: String = self.conn.query_row(
                            "SELECT name FROM symbols WHERE id = ?1",
                            [stored.id],
                            |r| r.get(0),
                        )?;
                        if preferred_name(&s.name, &now) {
                            rename.execute(params![stored.id, s.name])?;
                            stored.name = name_hash(&s.name);
                        } else {
                            stored.name = name_hash(&now);
                        }
                    }
                    self.symbols.insert(s.usr.clone(), stored);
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
                        start
                    ])?;
                    let id = self.conn.last_insert_rowid();
                    ids[i] = id;
                    let name = name_hash(&s.name);
                    self.symbols.insert(
                        s.usr.clone(),
                        Stored {
                            id,
                            rank,
                            place,
                            name,
                            external: s.flags & flag::EXTERNAL != 0,
                        },
                    );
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
        let mut occ = Occurrences::load(self.conn, unit)?;
        let mut asg = self.conn.prepare_cached(
            "INSERT INTO assigns (unit, file, start, line, slot, value, container, element)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        let mut receiver = self.conn.prepare_cached(
            "INSERT INTO receiver_args (unit, file, start, line, slot, value, container)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        let mut own = self
            .conn
            .prepare_cached("UPDATE files SET owner = ?2, shared = ?3 WHERE id = ?1")?;
        let mut taken = self.conn.prepare_cached(
            "SELECT owner FROM files WHERE id = ?1 AND owner IS NOT NULL AND owner != ?2",
        )?;
        for f in &facts.files {
            let file = paths[f.path as usize];
            if !f.shared {
                if claims.owner(&facts.paths[f.path as usize]) != Some(unit as u32) {
                    continue;
                }
                let loser: Option<i64> = taken.query_row([file, unit], |r| r.get(0)).optional()?;
                if let Some(loser) = loser {
                    self.conn.execute(
                        "DELETE FROM occurrences WHERE unit = ?1 AND file = ?2",
                        [loser, file],
                    )?;
                    self.conn.execute(
                        "DELETE FROM assigns WHERE unit = ?1 AND file = ?2",
                        [loser, file],
                    )?;
                    self.conn.execute(
                        "DELETE FROM receiver_args WHERE unit = ?1 AND file = ?2",
                        [loser, file],
                    )?;
                }
            }
            own.execute(params![file, (!f.shared).then_some(unit), f.shared])?;
            for o in &f.occurrences {
                if o.symbol == NONE {
                    continue;
                }
                occ.record(Site {
                    file,
                    start: o.start,
                    len: o.len,
                    line: o.line,
                    symbol: ids[o.symbol as usize],
                    role: o.role,
                    container: map(o.container),
                    receiver: map(o.receiver),
                    element: o.element,
                })?;
            }
            for arg in &f.receivers {
                receiver.execute(params![
                    unit,
                    file,
                    arg.start,
                    arg.line,
                    ids[arg.slot as usize],
                    map(arg.value),
                    ids[arg.container as usize]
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
                    map(a.container),
                    a.element
                ])?;
            }
        }

        occ.finish(self.conn)?;
        let mut dep = self.conn.prepare_cached(
            "INSERT OR IGNORE INTO unit_deps (unit, file, reached) VALUES (?1, ?2, ?3)",
        )?;
        let mut reached = vec![false; paths.len()];
        for &id in &facts.reached {
            reached[id as usize] = true;
        }
        for &d in &facts.deps {
            dep.execute(params![unit, paths[d as usize], reached[d as usize]])?;
        }
        let d = &facts.diagnostics;
        self.conn.prepare_cached(
            "UPDATE units SET errors=?2, failed=0, problem=?3, problem_file=?4, problem_line=?5 WHERE id=?1"
        )?.execute(params![unit,d.errors as i64,d.message,d.file,d.line])?;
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

pub fn track_changes(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TEMP TRIGGER count_added_symbols AFTER INSERT ON main.symbols
         BEGIN
             UPDATE meta SET value=value+1 WHERE key='symbol_count';
             INSERT OR IGNORE INTO touched VALUES (new.id);
         END;
         CREATE TEMP TRIGGER count_removed_symbols AFTER DELETE ON main.symbols
         BEGIN
             UPDATE meta SET value=value-1 WHERE key='symbol_count';
         END;
         CREATE TEMP TRIGGER changed_location AFTER UPDATE OF file,line,start,flags ON main.symbols
         WHEN old.file IS NOT new.file OR old.line IS NOT new.line OR old.start IS NOT new.start
              OR old.flags != new.flags
         BEGIN
             INSERT OR IGNORE INTO placed VALUES (new.id);
         END;",
    )?;
    for (event, row) in [("INSERT", "new"), ("DELETE", "old")] {
        conn.execute_batch(&format!(
            "CREATE TEMP TRIGGER track_{event} AFTER {event} ON main.occurrences
             BEGIN
                 INSERT OR IGNORE INTO changed VALUES ({row}.file);
                 INSERT OR IGNORE INTO sources SELECT {row}.container WHERE {row}.container IS NOT NULL;
                 INSERT OR IGNORE INTO placed SELECT {row}.symbol WHERE {row}.role & 3 != 0;
                 INSERT OR IGNORE INTO touched VALUES ({row}.symbol);
                 INSERT OR IGNORE INTO touched SELECT {row}.container WHERE {row}.container IS NOT NULL;
             END;"
        ))?;
    }
    Ok(())
}

pub fn touch_assignments(conn: &Connection, unit: i64) -> Result<()> {
    for sql in [
        "INSERT OR IGNORE INTO touched SELECT slot FROM receiver_args WHERE unit=?1",
        "INSERT OR IGNORE INTO touched SELECT slot FROM assigns WHERE unit=?1",
        "INSERT OR IGNORE INTO touched SELECT value FROM assigns WHERE unit=?1",
        "INSERT OR IGNORE INTO sources SELECT slot FROM assigns WHERE unit=?1",
    ] {
        conn.prepare_cached(sql)?.execute([unit])?;
    }
    Ok(())
}

pub fn rebuild_edges(conn: &Connection, full: bool) -> Result<usize> {
    let shared: HashSet<i64> = conn
        .prepare("SELECT id FROM files WHERE shared = 1")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_>>()?;
    let mut seen: HashSet<(i64, i64, i64, i64, u16)> = HashSet::new();

    let mut edges: HashMap<(i64, i64, EdgeKind), (u16, u32)> = HashMap::new();
    {
        let mut st = conn.prepare(&format!(
            "SELECT o.container,o.symbol,o.role,o.file,o.start,s.kind FROM {} occurrences o
             JOIN symbols s ON s.id=o.symbol WHERE o.container IS NOT NULL {}",
            if full { "" } else { "sources t CROSS JOIN" },
            if full { "" } else { "AND o.container=t.id" }
        ))?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let src: i64 = r.get(0)?;
            let dst: i64 = r.get(1)?;
            let role: u16 = r.get(2)?;
            let file: i64 = r.get(3)?;
            if shared.contains(&file) && !seen.insert((file, r.get(4)?, src, dst, role)) {
                continue;
            }
            let kind = Kind::from_u8(r.get(5)?);
            if matches!(kind, Kind::Param | Kind::Local) && role & crate::model::role::CALL == 0 {
                continue;
            }
            if src == dst && role & crate::model::role::CALL == 0 {
                continue;
            }
            if let Some(k) = EdgeKind::classify(role, kind) {
                let e = edges.entry((src, dst, k)).or_default();
                e.0 |= role;
                e.1 += 1;
            }
        }
        let mut st = conn.prepare(if full {
            "SELECT slot, value, file, start FROM assigns"
        } else {
            "SELECT slot,value,file,start FROM sources t CROSS JOIN assigns a WHERE a.slot=t.id"
        })?;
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

    let removed = conn.execute(
        if full {
            "DELETE FROM edges"
        } else {
            "DELETE FROM edges WHERE src IN (SELECT id FROM sources)"
        },
        [],
    )?;
    let mut ins =
        conn.prepare("INSERT INTO edges (src, dst, kind, roles, n) VALUES (?1, ?2, ?3, ?4, ?5)")?;
    for ((src, dst, kind), (roles, n)) in &edges {
        ins.execute(params![src, dst, *kind as u8, roles, n])?;
    }
    if !full {
        conn.execute(
            "UPDATE meta SET value=value+?1 WHERE key='edge_count'",
            [edges.len() as i64 - removed as i64],
        )?;
    }
    Ok(edges.len())
}

pub fn totals(conn: &Connection, full: bool) -> Result<(usize, i64)> {
    if !full {
        let cached = conn
            .query_row(
                "SELECT CAST(e.value AS INTEGER), CAST(s.value AS INTEGER)
             FROM meta e, meta s WHERE e.key='edge_count' AND s.key='symbol_count'",
                [],
                |r| Ok((r.get::<_, i64>(0)? as usize, r.get(1)?)),
            )
            .optional()?;
        if let Some(counts) = cached {
            return Ok(counts);
        }
    }
    let (edges, symbols): (i64, i64) = conn.query_row(
        "SELECT (SELECT count(*) FROM edges), (SELECT count(*) FROM symbols)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    conn.execute(
        "INSERT OR REPLACE INTO meta VALUES ('edge_count',?1),('symbol_count',?2)",
        [edges, symbols],
    )?;
    Ok((edges as usize, symbols))
}

pub fn place_symbols(conn: &Connection, full: bool) -> Result<()> {
    let from = if full {
        "occurrences o INDEXED BY declarations"
    } else {
        "placed t CROSS JOIN occurrences o INDEXED BY declarations ON o.symbol = t.symbol"
    };
    let mut candidates = conn.prepare(&format!(
        "SELECT o.symbol, o.file, o.line, o.start, o.role & ?1 != 0 AS defined
         FROM {from} CROSS JOIN files f ON f.id = o.file
         WHERE o.role & 3 != 0
         ORDER BY o.symbol, defined DESC, f.path, o.start"
    ))?;
    let mut place = conn.prepare(
        "UPDATE symbols SET file=?2, line=?3, start=?4, flags=(flags & ?5) | ?6
         WHERE id=?1 AND (file IS NOT ?2 OR line IS NOT ?3 OR start IS NOT ?4
            OR (flags & ?7) != ?6)",
    )?;
    let mut rows = candidates.query([role::DEF])?;
    let mut previous = None;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        if previous == Some(id) {
            continue;
        }
        previous = Some(id);
        let defined = if r.get::<_, bool>(4)? {
            flag::DEFINED
        } else {
            0
        };
        place.execute(params![
            id,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            !flag::DEFINED,
            defined,
            flag::DEFINED
        ])?;
    }
    anchor_implicit_parameters(conn, full)
}

fn anchor_implicit_parameters(conn: &Connection, full: bool) -> Result<()> {
    let scope = if full {
        ""
    } else {
        "AND s.id IN (
            SELECT symbol FROM placed UNION ALL SELECT symbol FROM touched
            UNION ALL SELECT c.id FROM placed t CROSS JOIN symbols c ON c.parent=t.symbol
        )"
    };
    conn.execute(
        &format!(
            "UPDATE symbols AS s SET file=p.file, line=p.line, start=p.start
             FROM symbols AS p WHERE s.parent=p.id AND s.kind=?1 {scope}
             AND (s.file IS NOT p.file OR s.line IS NOT p.line OR s.start IS NOT p.start)
             AND NOT EXISTS (
                 SELECT 1 FROM occurrences o INDEXED BY declarations
                 WHERE o.symbol=s.id AND o.role & 3 != 0
             )"
        ),
        [Kind::Param as u8],
    )?;
    Ok(())
}

pub fn collect_garbage(conn: &Connection, full: bool) -> Result<()> {
    if !full {
        conn.execute_batch(
            "WITH RECURSIVE ancestors(id) AS (
                 SELECT symbol FROM touched
                 UNION
                 SELECT s.parent FROM ancestors a CROSS JOIN symbols s
                 WHERE s.id = a.id AND s.parent IS NOT NULL
             )
             INSERT OR IGNORE INTO touched SELECT id FROM ancestors;",
        )?;
    }
    let mut del = conn.prepare(&format!(
        "DELETE FROM symbols WHERE {}
        NOT EXISTS (SELECT 1 FROM occurrences WHERE symbol=symbols.id)
        AND NOT EXISTS (SELECT 1 FROM occurrences WHERE container=symbols.id)
        AND NOT EXISTS (SELECT 1 FROM receiver_args WHERE slot=symbols.id)
        AND NOT EXISTS (SELECT 1 FROM assigns WHERE slot=symbols.id)
        AND NOT EXISTS (SELECT 1 FROM assigns WHERE value=symbols.id)
        AND NOT EXISTS (SELECT 1 FROM symbols c WHERE c.parent=symbols.id)",
        if full {
            ""
        } else {
            "id IN (SELECT symbol FROM touched) AND"
        }
    ))?;
    while del.execute([])? != 0 {}
    Ok(())
}

pub fn reference_count(conn: &Connection, full: bool) -> Result<i64> {
    if full {
        conn.execute("INSERT OR IGNORE INTO changed SELECT id FROM files", [])?;
    }
    conn.execute_batch("UPDATE files SET refs=CASE WHEN shared=1 THEN
      (SELECT count(*) FROM (SELECT DISTINCT start,symbol,role FROM occurrences WHERE file=files.id))
      ELSE (SELECT count(*) FROM occurrences WHERE file=files.id) END
      WHERE id IN (SELECT id FROM changed)")?;
    conn.query_row("SELECT coalesce(sum(refs),0) FROM files", [], |r| r.get(0))
}
