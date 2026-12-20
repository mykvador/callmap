use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, params};

use crate::clang;
use crate::compdb::{self, Database, Unit};
use crate::db;
use crate::extract::{self, Claims, TuFacts};
use crate::model::flag;

pub struct Options {
    pub root: PathBuf,
    pub db: PathBuf,
    pub compdb: Option<PathBuf>,
    pub target: Option<String>,
    pub jobs: usize,
    pub verbose: bool,
}

pub struct Edit<'a> {
    pub file: &'a Path,
    pub preamble: &'a mut Option<clang::Preamble>,
}

pub enum Changes {
    All,
    Symbols(Vec<i64>),
}

pub struct Summary {
    pub changes: Option<Changes>,
    pub units: usize,
    pub reindexed: usize,
    pub failed: Vec<(PathBuf, String)>,
    pub with_errors: i64,
    pub symbols: i64,
    pub occurrences: i64,
    pub edges: usize,
    pub elapsed: Duration,
    pub timings: Timings,
}

#[derive(Default, serde::Serialize)]
pub struct Timings {
    plan: f64,
    parse: f64,
    ownership: f64,
    reconcile: f64,
    garbage: f64,
    symbols: f64,
    edges: f64,
    commit: f64,
}

#[derive(PartialEq, Eq)]
struct Job {
    id: i64,
    file: PathBuf,
    args: Vec<String>,
}

enum Done {
    Facts(i64, Box<TuFacts>),
    Failed(i64, PathBuf, String),
}

struct Plan {
    jobs: Vec<Job>,
    units: usize,
    changed: bool,
    only_saved: bool,
}

fn schedule(conn: &Connection, opts: &Options, saved: Option<&Path>) -> Result<Plan, String> {
    let sql = |e: rusqlite::Error| e.to_string();
    let prepared = input(conn, opts)?;
    let units = match &prepared {
        Some(entries) => entries.len(),
        None => conn
            .query_row("SELECT count(*) FROM units", [], |r| r.get::<_, i64>(0))
            .map_err(sql)? as usize,
    };
    if units == 0 {
        return Err("nothing to index: no .c files".into());
    }
    let mut only_saved = saved.is_some();
    let (jobs, changed) = plan(conn, prepared.as_deref(), units, |path| {
        only_saved &= saved == Some(Path::new(path));
    })
    .map_err(sql)?;
    Ok(Plan {
        jobs,
        units,
        changed,
        only_saved,
    })
}

fn previous_job(conn: &Connection, path: &Path) -> rusqlite::Result<Option<(Job, (i64, i64))>> {
    let name = path.to_string_lossy();
    let stamp = db::stat(&name);
    if stamp.0 < 0 {
        return Ok(None);
    }
    conn.query_row(
        "SELECT u.id,u.args FROM units u JOIN files f ON f.path=u.file
         WHERE u.file=?1 AND (f.mtime!=?2 OR f.size!=?3)",
        params![name, stamp.0, stamp.1],
        |row| {
            let args: String = row.get(1)?;
            Ok((
                Job {
                    id: row.get(0)?,
                    file: path.to_path_buf(),
                    args: args.split('\u{1f}').map(str::to_owned).collect(),
                },
                stamp,
            ))
        },
    )
    .optional()
}

fn parse_edit(
    index: &clang::Index,
    lib: &clang::Library,
    job: &Job,
    cache: &mut Option<clang::Preamble>,
) -> Option<clang::Tu> {
    let source = std::fs::read(&job.file).ok()?;
    if let Some(tu) = cache
        .as_ref()
        .and_then(|pch| pch.parse(index, &job.file, &job.args, &source))
    {
        return Some(tu);
    }
    *cache = None;
    let Some(prefix) = clang::Preamble::prefix(&source) else {
        return index.parse(&job.file, &job.args).ok();
    };
    std::thread::scope(|scope| {
        let build = scope.spawn(|| {
            clang::attach(lib);
            clang::Preamble::build(&job.file, &job.args, prefix)
        });
        let result = index.parse(&job.file, &job.args).ok();
        *cache = build.join().ok().flatten();
        result
    })
}

pub fn run(opts: &Options, edit: Option<Edit<'_>>) -> Result<Summary, String> {
    let started = Instant::now();
    let lib = clang::load()?;
    let mut conn = db::open_rw(&opts.db).map_err(|e| format!("{}: {e}", opts.db.display()))?;
    let sql = |e: rusqlite::Error| e.to_string();

    conn.execute_batch(
        "BEGIN IMMEDIATE;
        CREATE TEMP TABLE touched(symbol INTEGER PRIMARY KEY);
        CREATE TEMP TABLE placed(symbol INTEGER PRIMARY KEY);
        CREATE TEMP TABLE sources(id INTEGER PRIMARY KEY);
        CREATE TEMP TABLE replacing(id INTEGER PRIMARY KEY);
        CREATE TEMP TABLE changed(id INTEGER PRIMARY KEY);",
    )
    .map_err(sql)?;
    let hint = if let Some(edit) = edit {
        match previous_job(&conn, edit.file).map_err(sql)? {
            Some((job, stamp)) => Some((edit, job, stamp)),
            None => {
                *edit.preamble = None;
                None
            }
        }
    } else {
        None
    };
    let mut parsed_early = None;
    let Plan {
        mut jobs,
        units,
        changed,
        ..
    } = if let Some((edit, job, stamp)) = hint {
        std::thread::scope(|scope| -> Result<Plan, String> {
            let connection = &mut conn;
            let saved = Some(edit.file);
            let pending = scope.spawn(move || schedule(connection, opts, saved));
            let index = clang::Index::new();
            let parsed = parse_edit(&index, &lib, &job, edit.preamble);
            let plan = pending
                .join()
                .map_err(|_| "index planning thread failed")??;
            if plan.only_saved
                && plan.jobs.as_slice() == std::slice::from_ref(&job)
                && stamp == db::stat(&job.file.to_string_lossy())
            {
                parsed_early = parsed.map(|tu| (tu, index));
            } else {
                *edit.preamble = None;
            }
            Ok(plan)
        })?
    } else {
        schedule(&conn, opts, None)?
    };
    let mut timings = Timings {
        plan: started.elapsed().as_secs_f64(),
        ..Timings::default()
    };
    let full = jobs.len() == units;
    let mut reindexed = 0;
    let mut ambiguous: HashSet<(u8, String)> = serde_json::from_str(
        &conn
            .query_row(
                "SELECT coalesce((SELECT value FROM meta WHERE key='ambiguous'), '[]')",
                [],
                |r| r.get::<_, String>(0),
            )
            .map_err(sql)?,
    )
    .map_err(|e| e.to_string())?;
    let mut failed = Vec::new();
    let mut parsed = Vec::new();
    let mut progress = Progress::new(jobs.len(), opts.verbose);
    let mut rounds = 0;
    if changed {
        loop {
            if jobs.is_empty() {
                let now = Instant::now();
                if !full {
                    for &unit in &parsed {
                        db::touch_assignments(&conn, unit).map_err(sql)?;
                    }
                }
                jobs = reconcile_definitions(&conn, &mut ambiguous, full).map_err(sql)?;
                timings.reconcile += now.elapsed().as_secs_f64();
                if jobs.is_empty() {
                    break;
                }
                progress.total += jobs.len();
            }
            rounds += 1;
            if rounds > 16 {
                return Err("unstable header ownership or definitions".into());
            }
            reindexed += jobs.len();
            parsed.extend(jobs.iter().map(|j| j.id));
            let now = Instant::now();
            let mut claims = claims(&conn).map_err(sql)?;
            claims.ambiguous.clone_from(&ambiguous);
            timings.ownership += now.elapsed().as_secs_f64();
            let now = Instant::now();
            let round = parse(
                &lib,
                &conn,
                &jobs,
                claims,
                opts,
                &mut progress,
                parsed_early.take(),
            )
            .map_err(sql)?;
            timings.parse += now.elapsed().as_secs_f64();
            failed.extend(round.failed);
            let now = Instant::now();
            jobs = adopt_orphans(&conn, &opts.root).map_err(sql)?;
            timings.ownership += now.elapsed().as_secs_f64();
            progress.total += jobs.len();
        }
    }
    progress.finish();

    let mut finish = || -> rusqlite::Result<(usize, i64, i64)> {
        conn.execute(
            "INSERT OR IGNORE INTO meta(key,value) VALUES ('generation',lower(hex(randomblob(12))))",
            [],
        )?;
        conn.execute(
            "INSERT INTO meta(key,value) VALUES('cmake_target',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value!=excluded.value",
            [opts.target.as_deref().unwrap_or("")],
        )?;
        let commands = opts
            .compdb
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        conn.execute(
            "INSERT INTO meta(key,value) VALUES('compdb',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value!=excluded.value",
            [commands],
        )?;
        if changed {
            let now = Instant::now();
            db::collect_garbage(&conn, full)?;
            timings.garbage = now.elapsed().as_secs_f64();
            let now = Instant::now();
            db::place_symbols(&conn, full)?;
            timings.symbols = now.elapsed().as_secs_f64();
            let now = Instant::now();
            db::rebuild_edges(&conn, full)?;
            timings.edges = now.elapsed().as_secs_f64();
            conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('root', ?1), ('clang', ?2)",
                params![opts.root.display().to_string(), clang::version()],
            )?;
        }
        let now = Instant::now();
        let occurrences = db::reference_count(&conn, full)?;
        let (edges, symbols) = db::totals(&conn, full)?;
        conn.execute_batch("COMMIT")?;
        if changed {
            if parsed.len() * 10 >= units {
                conn.execute_batch("PRAGMA analysis_limit=1000; ANALYZE")?;
            }
            conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE)")?;
        }
        timings.commit = now.elapsed().as_secs_f64();
        Ok((edges, symbols, occurrences))
    };
    let (edges, symbols, occurrences) = finish().map_err(sql)?;

    let with_errors = conn
        .query_row("SELECT count(*) FROM units WHERE errors>0", [], |r| {
            r.get(0)
        })
        .map_err(sql)?;
    let changes = if !changed {
        None
    } else if full || parsed.len() * 10 >= units {
        Some(Changes::All)
    } else {
        let mut ids = conn
            .prepare("SELECT symbol FROM touched UNION SELECT symbol FROM placed")
            .map_err(sql)?;
        let ids = ids
            .query_map([], |row| row.get(0))
            .map_err(sql)?
            .collect::<rusqlite::Result<_>>()
            .map_err(sql)?;
        Some(Changes::Symbols(ids))
    };
    Ok(Summary {
        changes,
        units,
        reindexed,
        failed,
        with_errors,
        symbols,
        occurrences,
        edges,
        elapsed: started.elapsed(),
        timings,
    })
}

struct Round {
    failed: Vec<(PathBuf, String)>,
}

fn parse(
    lib: &clang::Library,
    conn: &Connection,
    jobs: &[Job],
    claims: Claims,
    opts: &Options,
    progress: &mut Progress,
    parsed: Option<(clang::Tu, clang::Index)>,
) -> rusqlite::Result<Round> {
    if let (Some(ready), [job]) = (parsed, jobs) {
        let facts = extract::extract(&ready.0, job.id as u32, &opts.root, &claims);
        db::Writer::new(conn)?.write(job.id, &facts, &claims)?;
        progress.tick(Some(&job.file), &opts.root);
        return Ok(Round { failed: Vec::new() });
    }
    let next = AtomicUsize::new(0);
    let workers = opts.jobs.clamp(1, jobs.len());
    let (tx, rx) = mpsc::sync_channel::<Done>(workers * 2);
    let mut round = Round { failed: Vec::new() };

    std::thread::scope(|s| {
        for _ in 0..workers {
            let tx = tx.clone();
            let (next, claims, root) = (&next, &claims, opts.root.as_path());
            s.spawn(move || {
                clang::attach(lib);
                let index = clang::Index::new();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    let done = match index.parse(&job.file, &job.args) {
                        Ok(tu) => Done::Facts(
                            job.id,
                            Box::new(extract::extract(&tu, job.id as u32, root, claims)),
                        ),
                        Err(code) => {
                            Done::Failed(job.id, job.file.clone(), format!("libclang error {code}"))
                        }
                    };
                    if tx.send(done).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);

        let mut writer = db::Writer::new(conn)?;
        let paths: HashMap<_, _> = jobs.iter().map(|j| (j.id, j.file.as_path())).collect();
        for done in rx {
            match done {
                Done::Facts(unit, facts) => {
                    writer.write(unit, &facts, &claims)?;
                    let path = paths.get(&unit).copied();
                    progress.tick(path, &opts.root);
                }
                Done::Failed(unit, path, why) => {
                    conn.execute("DELETE FROM occurrences WHERE unit=?1", [unit])?;
                    conn.execute(
                        "UPDATE units SET errors=1,failed=1,problem=?2,problem_file=NULL,problem_line=NULL
                         WHERE id=?1",
                        params![unit,&why],
                    )?;
                    progress.tick(Some(&path), &opts.root);
                    round.failed.push((path, why));
                }
            }
        }
        Ok::<_, rusqlite::Error>(())
    })?;
    Ok(round)
}

fn input(conn: &Connection, opts: &Options) -> Result<Option<Vec<Unit>>, String> {
    let Some(path) = &opts.compdb else {
        if opts.target.is_some() {
            return Err(
                "--target requires a CMake compilation database. Run callmap compdb --run first"
                    .into(),
            );
        }
        eprintln!(
            "no compile_commands.json found, guessing include paths. Try callmap compdb to see build options"
        );
        conn.execute("DELETE FROM meta WHERE key='commands_key'", [])
            .map_err(|e| e.to_string())?;
        return Ok(Some(compdb::guess(&opts.root)));
    };
    let error = |e| format!("{}: {e}", path.display());
    let database = Database::read(path)
        .and_then(|db| db.select(opts.target.as_deref()))
        .map_err(error)?;
    let key = database.key(&opts.root);
    let cached: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key='commands_key'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if cached.as_ref() == Some(&key) {
        return Ok(None);
    }
    let units = database.units().map_err(error)?;
    conn.execute(
        "INSERT OR REPLACE INTO meta VALUES('commands_key',?1)",
        [key],
    )
    .map_err(|e| e.to_string())?;
    Ok(Some(units))
}

fn plan(
    conn: &Connection,
    entries: Option<&[Unit]>,
    total: usize,
    mut changed: impl FnMut(&str),
) -> rusqlite::Result<(Vec<Job>, bool)> {
    let mut changed_files = HashSet::new();
    {
        let mut st = conn.prepare("SELECT id, path, mtime, size FROM files")?;
        let mut rows = st.query([])?;
        let mut up = conn.prepare("UPDATE files SET mtime = ?2, size = ?3 WHERE id = ?1")?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let path: String = r.get(1)?;
            let (mtime, size) = db::stat(&path);
            if (mtime, size) != (r.get(2)?, r.get(3)?) {
                changed(&path);
                changed_files.insert(id);
                up.execute(params![id, mtime, size])?;
            }
        }
    }

    let mut dirty: HashSet<i64> = HashSet::new();
    {
        let mut st = conn.prepare("SELECT DISTINCT unit FROM unit_deps WHERE file = ?1")?;
        for f in &changed_files {
            for u in st.query_map([f], |r| r.get(0))? {
                dirty.insert(u?);
            }
        }
    }

    let mut retry = conn.prepare(
        "SELECT id,failed,problem,coalesce(problem_file,file),args FROM units WHERE errors>0",
    )?;
    let mut issues = retry.query([])?;
    while let Some(r) = issues.next()? {
        if r.get::<_, bool>(1)?
            || header_now_exists(
                &r.get::<_, String>(2)?,
                &r.get::<_, String>(3)?,
                &r.get::<_, String>(4)?,
            )
        {
            dirty.insert(r.get(0)?);
        }
    }
    let Some(units) = entries else {
        if dirty.is_empty() {
            return Ok((Vec::new(), false));
        }
        if dirty.len() < total {
            db::track_changes(conn)?;
        }
        let mut jobs = requeue(conn, dirty)?;
        jobs.sort_unstable_by(|a, b| a.file.cmp(&b.file));
        return Ok((jobs, true));
    };
    let mut known: HashMap<(String, String), i64> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT id, file, args FROM units")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            known.insert((r.get(1)?, r.get(2)?), r.get(0)?);
        }
    }

    let mut jobs = Vec::new();
    let mut live = HashSet::new();
    for unit in units {
        let key = (unit.file.display().to_string(), unit.args.join("\u{1f}"));
        let id = match known.get(&key) {
            Some(&id) => id,
            None => {
                conn.execute(
                    "INSERT INTO units (file, args) VALUES (?1, ?2)",
                    params![key.0, key.1],
                )?;
                let id = conn.last_insert_rowid();
                dirty.insert(id);
                id
            }
        };
        live.insert(id);
        if dirty.contains(&id) {
            jobs.push(Job {
                id,
                file: unit.file.clone(),
                args: unit.args.clone(),
            });
        }
    }
    let gone: Vec<i64> = known
        .values()
        .copied()
        .filter(|id| !live.contains(id))
        .collect();
    dirty.extend(&gone);

    if !dirty.is_empty() && jobs.len() < total {
        db::track_changes(conn)?;
    }
    prepare_reindex(conn, &dirty)?;
    for u in &gone {
        conn.execute("DELETE FROM occurrences WHERE unit=?1", [u])?;
        conn.execute("DELETE FROM units WHERE id = ?1", [u])?;
    }

    jobs.sort_by_cached_key(|j| (j.file.display().to_string(), j.args.join("\u{1f}")));
    Ok((jobs, !dirty.is_empty()))
}

fn header_now_exists(problem: &str, file: &str, args: &str) -> bool {
    let Some(header) = problem
        .strip_prefix('\'')
        .and_then(|p| p.strip_suffix("' file not found"))
    else {
        return false;
    };
    if Path::new(file)
        .parent()
        .is_some_and(|p| p.join(header).is_file())
    {
        return true;
    }
    let mut args = args.split('\u{1f}');
    while let Some(flag) = args.next() {
        let path = match flag {
            "-isystem" | "-idirafter" | "-iquote" | "-I" => args.next(),
            _ => flag
                .strip_prefix("-I")
                .or_else(|| flag.strip_prefix("-iquote")),
        };
        if path.is_some_and(|p| Path::new(p).join(header).is_file()) {
            return true;
        }
    }
    false
}

fn prepare_reindex(conn: &Connection, units: &HashSet<i64>) -> rusqlite::Result<()> {
    let mut unplace: HashSet<i64> = HashSet::new();
    {
        let mut owned = conn.prepare("SELECT id FROM files WHERE owner = ?1")?;
        let mut shared = conn.prepare(
            "SELECT d.file FROM unit_deps d JOIN files f ON f.id = d.file
             WHERE d.unit = ?1 AND f.shared = 1",
        )?;
        for u in units {
            for f in owned.query_map([u], |r| r.get(0))? {
                unplace.insert(f?);
            }
            for f in shared.query_map([u], |r| r.get(0))? {
                unplace.insert(f?);
            }
        }
    }
    conn.execute("DELETE FROM replacing", [])?;
    for u in units {
        db::touch_assignments(conn, *u)?;
        conn.execute("INSERT INTO replacing VALUES (?1)", [u])?;
        conn.execute("DELETE FROM assigns WHERE unit = ?1", [u])?;
        conn.execute("DELETE FROM receiver_args WHERE unit = ?1", [u])?;
        conn.execute("UPDATE files SET owner = NULL WHERE owner = ?1", [u])?;
        conn.execute("DELETE FROM unit_deps WHERE unit = ?1", [u])?;
    }
    for f in &unplace {
        conn.execute(
            "UPDATE symbols SET file = NULL, line = NULL, start = NULL, flags = flags & ?2
             WHERE file = ?1
               AND NOT EXISTS (
                   SELECT 1 FROM occurrences o
                   WHERE o.symbol = symbols.id AND o.unit NOT IN replacing
                     AND (o.file = ?1 OR EXISTS (
                       SELECT 1 FROM unit_deps d WHERE d.unit = o.unit AND d.file = ?1)))
               AND NOT EXISTS (
                   SELECT 1 FROM symbols m JOIN occurrences o ON o.symbol = m.id
                   WHERE m.parent = symbols.id AND o.unit NOT IN replacing
                     AND (o.file = ?1 OR EXISTS (
                       SELECT 1 FROM unit_deps d WHERE d.unit = o.unit AND d.file = ?1)))",
            params![f, (!flag::DEFINED) as i64],
        )?;
    }
    Ok(())
}

fn reconcile_definitions(
    conn: &Connection,
    old: &mut HashSet<(u8, String)>,
    full: bool,
) -> rusqlite::Result<Vec<Job>> {
    let mut current = if full { HashSet::new() } else { old.clone() };
    if !full {
        let mut st = conn.prepare(
            "SELECT DISTINCT s.kind,s.name FROM placed t CROSS JOIN symbols s
            WHERE t.symbol=s.id AND s.kind IN (1,8) AND s.flags & 1=0",
        )?;
        let mut check = conn.prepare(
            "SELECT min(o.file)!=max(o.file) FROM symbols s CROSS JOIN occurrences o
            WHERE s.name=?1 AND s.kind=?2 AND s.flags & 1=0 AND o.symbol=s.id AND o.role & 1 != 0",
        )?;
        for name in st.query_map([], |r| Ok((r.get::<_, u8>(0)?, r.get::<_, String>(1)?)))? {
            let name = name?;
            if check
                .query_row(params![&name.1, name.0], |r| r.get::<_, Option<bool>>(0))?
                .unwrap_or(false)
            {
                current.insert(name);
            } else {
                current.remove(&name);
            }
        }
    } else {
        let mut st = conn.prepare(
            "SELECT s.kind,s.name FROM occurrences o INDEXED BY declarations
             JOIN symbols s ON s.id=o.symbol
             WHERE o.role & 3 != 0 AND o.role & 1 != 0 AND s.kind IN (1,8) AND s.flags & 1 = 0
             GROUP BY s.kind, s.name HAVING min(o.file) != max(o.file)",
        )?;
        current = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
    }
    if *old == current {
        return Ok(vec![]);
    }
    let mut ids = HashSet::new();
    let mut st = conn.prepare(
        "SELECT o.unit FROM symbols s JOIN occurrences o ON o.symbol=s.id
        WHERE s.name=?1 AND s.kind=?2 AND s.flags & 1=0 AND o.role & 1 != 0",
    )?;
    for name in old.symmetric_difference(&current) {
        for id in st.query_map(params![&name.1, name.0], |r| r.get::<_, i64>(0))? {
            ids.insert(id?);
        }
    }
    *old = current;
    conn.execute(
        "INSERT OR REPLACE INTO meta VALUES('ambiguous', ?1)",
        [serde_json::to_string(old).unwrap()],
    )?;
    requeue(conn, ids)
}

fn ranks(conn: &Connection) -> rusqlite::Result<HashMap<u32, u32>> {
    let mut st = conn.prepare("SELECT id FROM units ORDER BY file, args")?;
    let ids = st.query_map([], |r| r.get::<_, i64>(0))?;
    let mut rank = HashMap::new();
    for (i, id) in ids.enumerate() {
        rank.insert(id? as u32, i as u32);
    }
    Ok(rank)
}

fn unowned_headers(conn: &Connection) -> rusqlite::Result<HashMap<String, u32>> {
    let mut stmt = conn.prepare(
        "SELECT f.path, (
           SELECT u.id FROM unit_deps d JOIN units u ON u.id=d.unit
           WHERE d.file=f.id AND d.reached=1 ORDER BY u.file,u.args LIMIT 1
         ) FROM files f WHERE f.owner IS NULL AND f.shared=0",
    )?;
    let mut result = HashMap::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if let Some(unit) = row.get::<_, Option<i64>>(1)? {
            result.insert(row.get(0)?, unit as u32);
        }
    }
    Ok(result)
}

fn claims(conn: &Connection) -> rusqlite::Result<Claims> {
    let rank = ranks(conn)?;
    let mut st = conn.prepare("SELECT path, owner FROM files WHERE owner IS NOT NULL")?;
    let owners = st
        .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u32)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut floor = unowned_headers(conn)?;
    for unit in floor.values_mut() {
        *unit = rank.get(unit).copied().unwrap_or(u32::MAX);
    }
    Ok(Claims::new(owners, rank, floor))
}

fn adopt_orphans(conn: &Connection, root: &Path) -> rusqlite::Result<Vec<Job>> {
    let picked = unowned_headers(conn)?
        .into_iter()
        .filter(|(path, _)| Path::new(path).starts_with(root))
        .map(|(_, id)| i64::from(id))
        .collect();
    requeue(conn, picked)
}

fn requeue(conn: &Connection, picked: HashSet<i64>) -> rusqlite::Result<Vec<Job>> {
    prepare_reindex(conn, &picked)?;

    let mut jobs = Vec::new();
    let mut st = conn.prepare("SELECT id, file, args FROM units WHERE id = ?1")?;
    for &id in &picked {
        let (file, args): (String, String) = st.query_row([id], |r| Ok((r.get(1)?, r.get(2)?)))?;
        let args: Vec<String> = args.split('\u{1f}').map(str::to_owned).collect();
        jobs.push(Job {
            id,
            file: PathBuf::from(file),
            args,
        });
    }
    Ok(jobs)
}

struct Progress {
    total: usize,
    done: usize,
    tty: bool,
    verbose: bool,
    last: Instant,
}

impl Progress {
    fn new(total: usize, verbose: bool) -> Progress {
        Progress {
            total,
            done: 0,
            tty: std::io::stderr().is_terminal(),
            verbose,
            last: Instant::now(),
        }
    }

    fn tick(&mut self, path: Option<&Path>, root: &Path) {
        self.done += 1;
        let shown = path
            .map(|p| p.strip_prefix(root).unwrap_or(p).display().to_string())
            .unwrap_or_default();
        let mut err = std::io::stderr().lock();
        if self.verbose {
            let _ = writeln!(err, "[{}/{}] {shown}", self.done, self.total);
        } else if self.tty
            && (self.last.elapsed() > Duration::from_millis(80) || self.done == self.total)
        {
            self.last = Instant::now();
            let _ = write!(err, "\r\x1b[2K[{}/{}] {shown}", self.done, self.total);
        }
    }

    fn finish(&self) {
        if self.tty && !self.verbose && self.total > 0 {
            let _ = writeln!(std::io::stderr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn snapshot(db: &Path) -> Vec<String> {
        let conn = db::open_ro(db).unwrap();
        conn.prepare(
            "SELECT json_array('occ',f.path,o.start,o.len,o.line,s.usr,o.role,c.usr,r.usr,o.element)
             FROM occurrences o JOIN symbols s ON s.id=o.symbol JOIN files f ON f.id=o.file
             LEFT JOIN symbols c ON c.id=o.container LEFT JOIN symbols r ON r.id=o.receiver
             UNION ALL
             SELECT json_array('edge',s.usr,t.usr,e.kind,e.roles,e.n)
             FROM edges e JOIN symbols s ON s.id=e.src JOIN symbols t ON t.id=e.dst
             UNION ALL
             SELECT json_array('dep',f.path,d.reached) FROM files f JOIN unit_deps d ON d.file=f.id
             UNION ALL
             SELECT json_array('assign',f.path,a.start,a.line,s.usr,v.usr)
             FROM assigns a JOIN files f ON f.id=a.file JOIN symbols s ON s.id=a.slot
             JOIN symbols v ON v.id=a.value
             ORDER BY 1",
        ).unwrap().query_map([], |r|r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    #[test]
    fn watched_edits_match_fresh_indexes_after_header_and_flag_changes() {
        let path = std::env::temp_dir().join(format!("callmap-saved-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        let root = compdb::canonical(&path).unwrap();
        let src = root.join("main.c");
        let header = root.join("value.h");
        let commands = root.join("compile_commands.json");
        fs::write(
            root.join("types.h"),
            "#pragma once\n#include \"value.h\"\nstruct entry {int state;};\n",
        )
        .unwrap();
        let config = |value: u8| {
            let db = serde_json::json!([{
                "directory":root,"file":"main.c",
                "arguments":["clang",format!("-DFLAG={value}"),"-c","main.c"]
            }]);
            fs::write(&commands, db.to_string()).unwrap();
        };
        fs::write(root.join("names.h"), "#define CAT0(a, b) a##b\n#define CAT(a, b) CAT0(a,b)\n#define UNIQUE(x) int CAT(x,__COUNTER__)\n").unwrap();
        fs::write(root.join("first.h"), "UNIQUE(first);\n").unwrap();
        fs::write(root.join("second.h"), "UNIQUE(second);\n").unwrap();
        fs::write(root.join("late.h"), "UNIQUE(late);\n").unwrap();
        let edit = |suffix: &str| {
            fs::write(
                &src,
                format!(
                    r#"#include "types.h"
#include "names.h"
#include "first.h"
#include "second.h"
#if FLAG
#define APPLY(v) (v)--
#endif
UNIQUE(body);
void update{suffix}(struct entry *p) {{ APPLY(p->state); }}
#include "late.h"
"#
                ),
            )
            .unwrap()
        };
        config(0);
        fs::write(&header, "#define APPLY(v) (v)++\n").unwrap();
        let mut opts = Options {
            db: root.join("watched.db"),
            root: root.clone(),
            compdb: Some(commands.clone()),
            target: None,
            jobs: 1,
            verbose: false,
        };
        let mut preamble: Option<clang::Preamble> = None;
        for step in 0..8 {
            let previous = preamble.as_ref().map(|p| p.path().to_owned());
            match step {
                0 => edit(""),
                1 => edit("_next"),
                2 => edit("_cached"),
                3 => fs::write(&header, "#define APPLY(v) (v) = 0\n").unwrap(),
                4 => config(1),
                5 => edit("_next_flag"),
                6 => edit("_cached_with_new_flag"),
                _ => fs::write(root.join("late.h"), "UNIQUE(late_changed);\n").unwrap(),
            }
            let live = run(
                &opts,
                Some(Edit {
                    file: &src,
                    preamble: &mut preamble,
                }),
            )
            .unwrap();
            if matches!(step, 1 | 2 | 5 | 6) {
                assert!(preamble.is_some(), "uncached step {step}");
            }
            if matches!(step, 2 | 6) {
                assert_eq!(preamble.as_ref().unwrap().path(), previous.unwrap());
            }
            assert_eq!(live.with_errors, 0);
            assert_eq!(live.reindexed, 1);
            let prev = std::mem::replace(&mut opts.db, root.join(format!("fresh{step}.db")));
            let clean = run(&opts, None).unwrap();
            assert_eq!(live.symbols, clean.symbols);
            assert_eq!(snapshot(&prev), snapshot(&opts.db), "step {step}");
            opts.db = prev;
        }
        let _ = fs::remove_dir_all(root);
    }
}
