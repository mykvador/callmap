use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use notify::{EventKind, RecursiveMode, Watcher};

use crate::{
    IndexArgs, clang, compdb, db, index,
    indexer::Changes,
    search::Names,
    server::{App, Revisions},
};

pub fn prepare(
    cache: &Mutex<clang::HeaderCache>,
    conn: &rusqlite::Connection,
    file: &str,
    source: &[u8],
) {
    let Ok(mut headers) = cache.try_lock() else {
        return;
    };
    let args = conn.query_row(
        "SELECT args FROM units WHERE file=?1 GROUP BY file HAVING count(*)=1 AND max(errors)=0",
        [file],
        |r| r.get::<_, String>(0),
    );
    if let Ok(args) = args {
        let flags: Vec<_> = args.split('\u{1f}').map(str::to_owned).collect();
        headers.prepare(std::path::Path::new(file), &flags, source);
    }
}

pub fn start(app: &mut App, args: IndexArgs) -> Result<(), String> {
    let (send, recv) = mpsc::sync_channel(1);
    let root = app.root.clone();
    let index_dir = root.join(".callmap");
    let git = root.join(".git");
    let mut watcher =
        notify::recommended_watcher(move |result: notify::Result<notify::Event>| match result {
            Ok(e)
                if !matches!(e.kind, EventKind::Access(_))
                    && e.paths
                        .iter()
                        .any(|p| !p.starts_with(&index_dir) && !p.starts_with(&git)) =>
            {
                let file = e
                    .paths
                    .into_iter()
                    .rev()
                    .find(|p| p.extension().is_some_and(|ext| ext == "c"));
                let _ = send.try_send(file);
            }
            Err(e) => eprintln!("watch: {e}"),
            _ => {}
        })
        .map_err(|e| e.to_string())?;
    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|e| e.to_string())?;
    if let Some(p) = args.compdb.as_ref().and_then(|p| compdb::canonical(p).ok()) {
        if !p.starts_with(&root) {
            watcher
                .watch(&p, RecursiveMode::NonRecursive)
                .map_err(|e| e.to_string())?;
        }
    }
    let names = app.names.clone();
    let db = app.db.clone();
    let revision = Revisions::start();
    app.revision = Some(revision.clone());
    let lib = clang::load()?;
    let headers = Arc::new(Mutex::new(clang::HeaderCache::new(lib.clone())));
    app.headers = Some(headers.clone());
    std::thread::spawn(move || {
        let _watcher = watcher;
        clang::attach(&lib);
        let refresh = |saved: Option<&std::path::Path>| -> Result<(), String> {
            let mut headers = headers.lock().unwrap();
            if saved.is_none() {
                headers.clear();
            }
            let edit = saved.map(|file| crate::indexer::Edit {
                file,
                headers: &mut headers,
            });
            let Some(changes) = index(&args, false, edit)? else {
                return Ok(());
            };
            drop(headers);
            let conn = db::open_ro(&db).map_err(|e| e.to_string())?;
            let ids = match changes {
                Changes::All => None,
                Changes::Symbols(ids) => Some(ids),
            };
            let next = Names::select(&conn, &root, ids.as_deref()).map_err(|e| e.to_string())?;
            {
                let mut names = names.write().unwrap();
                match ids {
                    Some(ids) => names.replace(ids, next),
                    None => *names = next,
                }
            }
            revision.publish();
            Ok(())
        };
        while let Ok(mut saved) = recv.recv() {
            let first = Instant::now();
            while first.elapsed() < Duration::from_millis(250) {
                let Ok(next) = recv.recv_timeout(Duration::from_millis(20)) else {
                    break;
                };
                saved = next.or(saved);
            }
            if let Err(e) = refresh(saved.as_deref()) {
                eprintln!("watch: {e}");
            }
        }
    });
    Ok(())
}
