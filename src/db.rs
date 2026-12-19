use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use crate::extract::{Claims, NONE, TuFacts, preferred_name};
use crate::model::{EdgeKind, Kind, flag, role};

pub type Result<T> = rusqlite::Result<T>;

const SCHEMA_VERSION: i64 = 4;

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
    -- had code to walk in a guarded header, so takes part in owning it
    reached INTEGER NOT NULL DEFAULT 0,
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
    /// Hash of the stored name. One symbol can be spelled two ways, like a
    /// parameter renamed between prototypes; see `preferred_name`.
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
        let mut symbols = HashMap::new();
        let mut st = conn.prepare("SELECT usr, id, flags, file, line, start, name FROM symbols")?;
        for row in st.query_map([], |r| {
            let file: Option<i64> = r.get(3)?;
            let place = match file {
                Some(f) => Some((f, r.get(4)?, r.get(5)?)),
                None => None,
            };
            let name = name_hash(&r.get::<_, String>(6)?);
            Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, place, name))
        })? {
            let (usr, id, flags, place, name): (String, i64, u8, _, u64) = row?;
            let rank = place_rank(flags & flag::DEFINED != 0, place.is_some());
            let external = flags & flag::EXTERNAL != 0;
            symbols.insert(
                usr,
                Stored {
                    id,
                    rank,
                    place,
                    name,
                    external,
                },
            );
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

    pub fn write(&mut self, unit: i64, facts: &TuFacts, claims: &Claims) -> Result<()> {
        let mut paths = Vec::with_capacity(facts.paths.len());
        for p in &facts.paths {
            paths.push(self.file_id(p)?);
        }

        let mut ids = vec![0i64; facts.symbols.len()];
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
            match self.symbols.get(&s.usr).copied() {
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
                    // Seen declared outside the tree by any unit stays that
                    // way, whichever unit happens to win the place.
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
        let mut taken = self.conn.prepare_cached(
            "SELECT owner FROM files WHERE id = ?1 AND owner IS NOT NULL AND owner != ?2",
        )?;
        for f in &facts.files {
            let file = paths[f.path as usize];
            if !f.shared {
                // An earlier unit took the header after this one walked it.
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
                }
            }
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

        let mut dep = self.conn.prepare_cached(
            "INSERT OR IGNORE INTO unit_deps (unit, file, reached) VALUES (?1, ?2, ?3)",
        )?;
        for &d in &facts.deps {
            dep.execute(params![unit, paths[d as usize], facts.reached.contains(&d)])?;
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
    let mut seen: HashSet<(i64, i64, i64, i64, u16)> = HashSet::new();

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
            if shared.contains(&file) && !seen.insert((file, r.get(4)?, src, dst, role)) {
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

/// Puts every symbol declared inside the tree at its first definition, or
/// its first declaration if it has none, in path order. The writer already
/// picks places as units come in, but which units walked a header can shift
/// during a run; the occurrences left at the end are the settled answer.
pub fn place_symbols(conn: &Connection, parsed: &[i64], everything: bool) -> Result<usize> {
    let from = if everything {
        "occurrences o"
    } else {
        conn.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS touched (symbol INTEGER PRIMARY KEY);
             DELETE FROM touched;",
        )?;
        let mut st = conn.prepare_cached(
            "INSERT OR IGNORE INTO touched SELECT symbol FROM occurrences WHERE unit = ?1",
        )?;
        for u in parsed {
            st.execute([u])?;
        }
        "touched t JOIN occurrences o ON o.symbol = t.symbol"
    };
    conn.execute(
        &format!(
            "WITH first AS (
                 SELECT o.symbol, o.file, o.line, o.start, o.role & ?1 != 0 AS defined,
                        row_number() OVER (
                            PARTITION BY o.symbol
                            ORDER BY o.role & ?1 = 0, f.path, o.start
                        ) AS n
                 FROM {from} JOIN files f ON f.id = o.file
                 WHERE o.role & ?2 != 0
             )
             UPDATE symbols SET
                 file = first.file, line = first.line, start = first.start,
                 flags = CASE WHEN first.defined THEN flags | ?3 ELSE flags & ?4 END
             FROM first
             WHERE first.symbol = symbols.id AND first.n = 1"
        ),
        params![
            role::DEF,
            role::DEF | role::DECL,
            flag::DEFINED,
            (!flag::DEFINED) as i64
        ],
    )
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
