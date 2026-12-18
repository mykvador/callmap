use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};

use crate::clang;
use crate::compdb::Unit;
use crate::db;
use crate::extract::{self, Claims, TuFacts};
use crate::model::flag;

pub struct Options {
    pub root: PathBuf,
    pub db: PathBuf,
    pub jobs: usize,
    pub verbose: bool,
}

pub struct Summary {
    pub units: usize,
    pub reindexed: usize,
    pub failed: Vec<(PathBuf, String)>,
    pub with_errors: usize,
    pub symbols: i64,
    pub occurrences: i64,
    pub edges: usize,
    pub elapsed: Duration,
}

struct Job {
    id: i64,
    file: PathBuf,
    args: Vec<String>,
}

enum Done {
    Facts(i64, Box<TuFacts>),
    Failed(PathBuf, String),
}

pub fn run(units: Vec<Unit>, opts: &Options) -> Result<Summary, String> {
    let started = Instant::now();
    let lib = clang::load()?;
    let conn = db::open_rw(&opts.db).map_err(|e| format!("{}: {e}", opts.db.display()))?;
    let sql = |e: rusqlite::Error| e.to_string();

    let (mut jobs, mut reserved, wiped) = plan(&conn, &units).map_err(sql)?;
    let mut reindexed = 0;
    let mut failed = Vec::new();
    let mut with_errors = 0;
    let mut progress = Progress::new(jobs.len(), opts.verbose);
    // A header whose owner stopped including it (or vanished) would sit
    // unwalked forever; hand it to some unit that still includes it.
    for _ in 0..4 {
        if jobs.is_empty() {
            break;
        }
        reindexed += jobs.len();
        let taken = claimed(&conn).map_err(sql)?;
        let claims = Claims::new(taken, std::mem::take(&mut reserved));
        let round = parse(&lib, &conn, &jobs, claims, opts, &mut progress).map_err(sql)?;
        failed.extend(round.failed);
        with_errors += round.with_errors;
        jobs = adopt_orphans(&conn, &units, &opts.root).map_err(sql)?;
        progress.total += jobs.len();
    }
    progress.finish();

    let finish = || -> rusqlite::Result<(usize, i64, i64)> {
        if wiped {
            conn.execute_batch("BEGIN")?;
            db::collect_garbage(&conn)?;
            db::rebuild_edges(&conn)?;
            conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('root', ?1), ('clang', ?2)",
                params![opts.root.display().to_string(), clang::version()],
            )?;
            conn.execute_batch("COMMIT; ANALYZE; PRAGMA wal_checkpoint(TRUNCATE);")?;
        }
        let edges =
            conn.query_row("SELECT count(*) FROM edges", [], |r| r.get::<_, i64>(0))? as usize;
        let symbols = conn.query_row("SELECT count(*) FROM symbols", [], |r| r.get(0))?;
        let occurrences = conn.query_row(
            "SELECT (SELECT count(*) FROM occurrences o JOIN files f ON f.id = o.file WHERE f.shared = 0)
                  + (SELECT count(*) FROM (SELECT DISTINCT o.file, start, symbol, role
                        FROM occurrences o JOIN files f ON f.id = o.file WHERE f.shared = 1))",
            [],
            |r| r.get(0),
        )?;
        Ok((edges, symbols, occurrences))
    };
    let (edges, symbols, occurrences) = finish().map_err(sql)?;

    Ok(Summary {
        units: units.len(),
        reindexed,
        failed,
        with_errors,
        symbols,
        occurrences,
        edges,
        elapsed: started.elapsed(),
    })
}

struct Round {
    failed: Vec<(PathBuf, String)>,
    with_errors: usize,
}

fn parse(
    lib: &clang::Library,
    conn: &Connection,
    jobs: &[Job],
    claims: Claims,
    opts: &Options,
    progress: &mut Progress,
) -> rusqlite::Result<Round> {
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::sync_channel::<Done>(opts.jobs * 2);
    let mut round = Round {
        failed: Vec::new(),
        with_errors: 0,
    };

    std::thread::scope(|s| {
        for _ in 0..opts.jobs.max(1) {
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
                            Done::Failed(job.file.clone(), format!("libclang error {code}"))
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
        let mut batch = 0;
        conn.execute_batch("BEGIN")?;
        for done in rx {
            match done {
                Done::Facts(unit, facts) => {
                    if facts.errors > 0 {
                        round.with_errors += 1;
                    }
                    writer.write(unit, &facts)?;
                    let path = jobs.iter().find(|j| j.id == unit).map(|j| j.file.as_path());
                    progress.tick(path, &opts.root);
                }
                Done::Failed(path, why) => {
                    progress.tick(Some(&path), &opts.root);
                    round.failed.push((path, why));
                }
            }
            batch += 1;
            if batch % 64 == 0 {
                conn.execute_batch("COMMIT; BEGIN")?;
            }
        }
        conn.execute_batch("COMMIT")
    })?;
    Ok(round)
}

/// Work out which units need parsing again and wipe what they produced
/// last time.
fn plan(
    conn: &Connection,
    units: &[Unit],
) -> rusqlite::Result<(Vec<Job>, HashMap<String, u32>, bool)> {
    conn.execute_batch("BEGIN")?;

    let mut known: HashMap<(String, String), i64> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT id, file, args FROM units")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            known.insert((r.get(1)?, r.get(2)?), r.get(0)?);
        }
    }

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
    let mut reserved = HashMap::new();
    {
        let mut st = conn.prepare("SELECT path, owner FROM files WHERE owner IS NOT NULL")?;
        for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (path, owner) = row?;
            if dirty.contains(&owner) {
                reserved.insert(path, owner as u32);
            }
        }
    }
    dirty.extend(&gone);

    wipe(conn, &dirty)?;
    for u in &gone {
        conn.execute("DELETE FROM units WHERE id = ?1", [u])?;
    }
    conn.execute_batch("COMMIT")?;

    // Big files first: the longest units start early and the tail stays short.
    jobs.sort_by_cached_key(|j| {
        std::cmp::Reverse(std::fs::metadata(&j.file).map_or(0, |m| m.len()))
    });
    Ok((jobs, reserved, !dirty.is_empty()))
}

fn wipe(conn: &Connection, units: &HashSet<i64>) -> rusqlite::Result<()> {
    // Symbols placed in a file one of these units walked lose their place;
    // the reparse puts them back, or another unit's declaration takes over.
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
    for u in units {
        conn.execute("DELETE FROM occurrences WHERE unit = ?1", [u])?;
        conn.execute("DELETE FROM assigns WHERE unit = ?1", [u])?;
        conn.execute("UPDATE files SET owner = NULL WHERE owner = ?1", [u])?;
        conn.execute("DELETE FROM unit_deps WHERE unit = ?1", [u])?;
    }
    for f in &unplace {
        conn.execute(
            "UPDATE symbols SET file = NULL, line = NULL, col = NULL, flags = flags & ?2 WHERE file = ?1",
            params![f, (!flag::DEFINED) as i64],
        )?;
    }
    Ok(())
}

fn claimed(conn: &Connection) -> rusqlite::Result<HashMap<String, u32>> {
    let mut st = conn.prepare("SELECT path, owner FROM files WHERE owner IS NOT NULL")?;
    st.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u32)))?
        .collect()
}

/// Guarded headers that were walked once but have no owner now. For each,
/// pick a unit that still includes it and queue that unit for a full reparse.
fn adopt_orphans(conn: &Connection, units: &[Unit], root: &Path) -> rusqlite::Result<Vec<Job>> {
    let picked: HashSet<i64> = {
        let mut st = conn.prepare(
            "SELECT f.path, min(d.unit) FROM files f JOIN unit_deps d ON d.file = f.id
             WHERE f.shared = 0 AND f.owner IS NULL GROUP BY f.id",
        )?;
        st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .filter_map(|r| match r {
                Ok((path, unit)) => Path::new(&path).starts_with(root).then_some(Ok(unit)),
                Err(e) => Some(Err(e)),
            })
            .collect::<rusqlite::Result<_>>()?
    };
    if picked.is_empty() {
        return Ok(Vec::new());
    }
    conn.execute_batch("BEGIN")?;
    wipe(conn, &picked)?;
    conn.execute_batch("COMMIT")?;

    let mut jobs = Vec::new();
    let mut st = conn.prepare("SELECT id, file, args FROM units WHERE id = ?1")?;
    for &id in &picked {
        let (file, args): (String, String) = st.query_row([id], |r| Ok((r.get(1)?, r.get(2)?)))?;
        let args: Vec<String> = args.split('\u{1f}').map(str::to_owned).collect();
        if units.iter().any(|u| u.file == Path::new(&file)) {
            jobs.push(Job {
                id,
                file: PathBuf::from(file),
                args,
            });
        }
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
