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

    let (jobs, taken) = plan(&conn, &units).map_err(|e| e.to_string())?;
    let reindexed = jobs.len();
    let claims = Claims::new(taken);
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::sync_channel::<Done>(opts.jobs * 2);

    let mut failed = Vec::new();
    let mut with_errors = 0;
    let write_result: Result<(), rusqlite::Error> = std::thread::scope(|s| {
        for _ in 0..opts.jobs.max(1) {
            let tx = tx.clone();
            let (lib, jobs, next, claims, root) =
                (&lib, &jobs, &next, &claims, opts.root.as_path());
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

        let mut writer = db::Writer::new(&conn)?;
        let mut progress = Progress::new(jobs.len(), opts.verbose);
        let mut batch = 0;
        conn.execute_batch("BEGIN")?;
        for done in rx {
            match done {
                Done::Facts(unit, facts) => {
                    if facts.errors > 0 {
                        with_errors += 1;
                    }
                    writer.write(unit, &facts)?;
                    let path = jobs.iter().find(|j| j.id == unit).map(|j| j.file.as_path());
                    progress.tick(path, &opts.root);
                }
                Done::Failed(path, why) => {
                    progress.tick(Some(&path), &opts.root);
                    failed.push((path, why));
                }
            }
            batch += 1;
            if batch % 64 == 0 {
                conn.execute_batch("COMMIT; BEGIN")?;
            }
        }
        conn.execute_batch("COMMIT")?;
        progress.finish();
        Ok(())
    });
    write_result.map_err(|e| e.to_string())?;

    let finish = || -> rusqlite::Result<(usize, i64, i64)> {
        conn.execute_batch("BEGIN")?;
        db::collect_garbage(&conn)?;
        let edges = db::rebuild_edges(&conn)?;
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('root', ?1), ('clang', ?2)",
            params![opts.root.display().to_string(), clang::version()],
        )?;
        conn.execute_batch("COMMIT; ANALYZE; PRAGMA wal_checkpoint(TRUNCATE);")?;
        let symbols = conn.query_row("SELECT count(*) FROM symbols", [], |r| r.get(0))?;
        let occurrences = conn.query_row("SELECT count(*) FROM occurrences", [], |r| r.get(0))?;
        Ok((edges, symbols, occurrences))
    };
    let (edges, symbols, occurrences) = finish().map_err(|e| e.to_string())?;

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

/// Work out which units need parsing again, wipe what they produced last
/// time, and return the files that stay claimed by untouched units.
fn plan(conn: &Connection, units: &[Unit]) -> rusqlite::Result<(Vec<Job>, HashMap<String, u32>)> {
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
    dirty.extend(&gone);

    let wipe: Vec<i64> = {
        let mut st = conn.prepare("SELECT id FROM files WHERE owner = ?1")?;
        let mut out = Vec::new();
        for u in &dirty {
            for f in st.query_map([u], |r| r.get(0))? {
                out.push(f?);
            }
        }
        out
    };
    for f in &wipe {
        conn.execute("DELETE FROM occurrences WHERE file = ?1", [f])?;
        conn.execute("DELETE FROM assigns WHERE file = ?1", [f])?;
        conn.execute(
            "UPDATE symbols SET file = NULL, line = NULL, col = NULL, flags = flags & ?2 WHERE file = ?1",
            params![f, (!flag::DEFINED) as i64],
        )?;
        conn.execute("UPDATE files SET owner = NULL WHERE id = ?1", [f])?;
    }
    for u in &dirty {
        conn.execute("DELETE FROM unit_deps WHERE unit = ?1", [u])?;
    }
    for u in &gone {
        conn.execute("DELETE FROM units WHERE id = ?1", [u])?;
    }

    let mut taken = HashMap::new();
    {
        let mut st = conn.prepare("SELECT path, owner FROM files WHERE owner IS NOT NULL")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            taken.insert(r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u32);
        }
    }
    conn.execute_batch("COMMIT")?;

    // Big files first: the longest units start early and the tail stays short.
    jobs.sort_by_cached_key(|j| {
        std::cmp::Reverse(std::fs::metadata(&j.file).map_or(0, |m| m.len()))
    });
    Ok((jobs, taken))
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
