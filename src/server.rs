use std::collections::HashMap;
use std::io::Cursor;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Value, json};
use tiny_http::{Header, Method, Request, Response, Server};

use crate::db;
use crate::model::{EdgeKind, Kind, flag, role};
use crate::query::{Access, Query, relative};
use crate::search::Names;
use clap::ValueEnum;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

pub struct App {
    pub root: PathBuf,
    pub db: PathBuf,
    pub names: Arc<RwLock<Names>>,
    pub revision: Option<Arc<AtomicU64>>,
}

impl App {
    pub fn load(root: PathBuf, db_path: PathBuf) -> Result<App, String> {
        let conn = db::open_ro(&db_path).map_err(|e| e.to_string())?;
        let names = Names::load(&conn, &root).map_err(|e| e.to_string())?;
        Ok(App {
            root,
            db: db_path,
            names: Arc::new(RwLock::new(names)),
            revision: None,
        })
    }
}

pub fn bind(host: &str, port: u16) -> Result<(Server, SocketAddr), String> {
    let mut last = String::new();
    for p in port..port.saturating_add(20) {
        match Server::http((host, p)) {
            Ok(s) => {
                let addr = s.server_addr().to_ip().ok_or("not an IP listener")?;
                return Ok((s, addr));
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("cannot listen on {host}:{port}: {last}"))
}

pub fn serve(server: Server, app: App, threads: usize) {
    let server = Arc::new(server);
    let app = Arc::new(app);
    std::thread::scope(|s| {
        for _ in 0..threads.max(1) {
            let (server, app) = (server.clone(), app.clone());
            s.spawn(move || {
                let conn = match db::open_ro(&app.db) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("callmap: {e}");
                        return;
                    }
                };
                for req in server.incoming_requests() {
                    handle(&app, &conn, req);
                }
            });
        }
    });
}

fn handle(app: &App, conn: &Connection, req: Request) {
    if *req.method() != Method::Get {
        let _ = req.respond(Response::empty(405));
        return;
    }
    let url = req.url().to_owned();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let q = parse_query(query);

    if let Some(endpoint) = path.strip_prefix("/api/") {
        let result = (|| {
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            api(app, &tx, endpoint, &q)
        })();
        let (status, body) = match result {
            Ok(Some(v)) => (200, v),
            Ok(None) => (404, json!({ "error": "not found" })),
            Err(e) => (500, json!({ "error": e })),
        };
        let body = serde_json::to_vec(&body).unwrap_or_default();
        let resp = Response::from_data(body)
            .with_status_code(status)
            .with_header(header("Content-Type", "application/json"))
            .with_header(header("Cache-Control", "no-store"));
        let _ = req.respond(resp);
        return;
    }

    let name = if path == "/" {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    let resp = match assets::get(name).or_else(|| {
        (!name.contains('.'))
            .then(|| assets::get("index.html"))
            .flatten()
    }) {
        Some((bytes, mime)) => Response::new(
            200.into(),
            vec![
                header("Content-Type", mime),
                header("Cache-Control", "no-cache"),
            ],
            Cursor::new(bytes.to_vec()),
            Some(bytes.len()),
            None,
        ),
        None => Response::new(
            404.into(),
            vec![],
            Cursor::new(b"not found".to_vec()),
            Some(9),
            None,
        ),
    };
    let _ = req.respond(resp);
}

fn api(
    app: &App,
    conn: &Connection,
    endpoint: &str,
    q: &HashMap<String, String>,
) -> Result<Option<Value>, String> {
    let query = Query::new(conn, &app.root);
    let id = |key: &str| q.get(key).and_then(|v| v.parse::<i64>().ok());

    let Ok(access) = Access::from_str(q.get("access").map_or("any", String::as_str), true) else {
        return Ok(None);
    };
    match endpoint {
        "status" => {
            let (generation,units,broken):(String,i64,i64)=conn.query_row(
                "SELECT (SELECT value FROM meta WHERE key='generation'),count(*),count(*) FILTER (WHERE errors>0) FROM units",
                [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
            ).map_err(|e|e.to_string())?;
            Ok(Some(json!({
                "name":app.root.file_name().unwrap_or_default().to_string_lossy(),
                "generation":generation,
                "units":units,"broken":broken,
                "revision":app.revision.as_ref().map(|v|v.load(Ordering::Acquire))
            })))
        }
        "revision" => Ok(Some(json!(
            app.revision.as_ref().map(|v| v.load(Ordering::Acquire))
        ))),
        "search" => {
            let limit = q
                .get("limit")
                .and_then(|v| v.parse().ok())
                .unwrap_or(40)
                .min(200);
            let names = app.names.read().unwrap();
            let kinds: &[Kind] = match q.get("kind").map(String::as_str) {
                Some("target") => &[Kind::Function, Kind::Field, Kind::Global],
                Some("function") => &[Kind::Function],
                Some("field") => &[Kind::Field],
                Some("global") => &[Kind::Global],
                Some("struct") => &[Kind::Struct],
                Some("file") => &[Kind::File],
                _ => &[],
            };
            let hits = names.search(q.get("q").map_or("", String::as_str), limit, kinds);
            Ok(Some(to_json(&hits)?))
        }
        "paths" => {
            let (Some(from), Some(to)) = (id("from"), id("to")) else {
                return Ok(None);
            };
            let avoid: Vec<i64> = q
                .get("avoid")
                .into_iter()
                .flat_map(|s| s.split(','))
                .filter_map(|s| s.parse().ok())
                .take(64)
                .collect();
            query
                .paths(
                    from,
                    to,
                    id("indirect") == Some(1),
                    id("limit").unwrap_or(3).clamp(1, 5) as usize,
                    &avoid,
                    access,
                )
                .map_err(|e| e.to_string())?
                .map(|v| to_json(&v))
                .transpose()
        }
        "impact" => {
            let Some(symbol) = id("id") else {
                return Ok(None);
            };
            query
                .impact(
                    symbol,
                    id("depth").unwrap_or(3).clamp(1, 12) as usize,
                    id("indirect") == Some(1),
                    q.get("q").map_or("", String::as_str),
                    id("offset").unwrap_or(0).max(0) as usize,
                    access,
                )
                .map_err(|e| e.to_string())?
                .map(|v| to_json(&v))
                .transpose()
        }
        "path" => {
            let (Some(from), Some(to)) = (id("from"), id("to")) else {
                return Ok(None);
            };
            query
                .path(from, to, id("indirect") == Some(1))
                .map_err(|e| e.to_string())?
                .map(|hops| to_json(&hops))
                .transpose()
        }
        "brief" => {
            let Some(id) = id("id") else { return Ok(None) };
            query
                .sym(id)
                .map_err(|e| e.to_string())?
                .map(|s| to_json(&s))
                .transpose()
        }
        "symbol" => {
            let Some(id) = id("id") else { return Ok(None) };
            match query.neighborhood(id).map_err(|e| e.to_string())? {
                Some(n) => Ok(Some(to_json(&n)?)),
                None => Ok(None),
            }
        }
        "sites" => {
            let (Some(src), Some(dst)) = (id("src"), id("dst")) else {
                return Ok(None);
            };
            let sites = query
                .sites(src, dst, q.contains_key("holds"), id("target"))
                .map_err(|e| e.to_string())?;
            Ok(Some(to_json(&sites)?))
        }
        "file" => {
            let Some(id) = id("id") else { return Ok(None) };
            file(app, conn, id).map_err(|e| e.to_string())
        }
        "tree" => tree(app, conn).map(Some).map_err(|e| e.to_string()),
        "diagnostics" => query
            .diagnostics(
                q.get("q").map_or("", String::as_str),
                id("offset").unwrap_or(0).max(0) as usize,
                200,
            )
            .map_err(|e| e.to_string())
            .and_then(|v| to_json(&v))
            .map(Some),
        "overview" => overview(app, conn).map(Some).map_err(|e| e.to_string()),
        _ => Ok(None),
    }
}

#[derive(Serialize)]
struct FileView {
    id: i64,
    symbol: Option<i64>,
    path: String,
    text: String,
    stale: bool,
    refs: Vec<i64>,
    symbols: HashMap<i64, (String, Kind)>,
}

fn file(app: &App, conn: &Connection, id: i64) -> rusqlite::Result<Option<Value>> {
    let row = conn.query_row(
        "SELECT path, mtime, size FROM files WHERE id = ?1",
        [id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        },
    );
    let Ok((path, mtime, size)) = row else {
        return Ok(None);
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return Ok(None);
    };
    let stale = db::stat(&path) != (mtime, size);

    let mut refs = Vec::new();
    let mut ids = Vec::new();
    let mut st = conn.prepare_cached(
        "SELECT DISTINCT start, len, symbol, role FROM occurrences WHERE file = ?1 AND role & ?2 = 0 ORDER BY start",
    )?;
    let rows = st.query_map(params![id, role::MACRO], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    let units = Utf16Offsets::new(&bytes);
    for r in rows {
        let (start, len, sym, role) = r?;
        let (a, b) = (units.at(start as usize), units.at((start + len) as usize));
        refs.extend([a as i64, (b - a) as i64, sym, role]);
        ids.push(sym);
    }
    ids.sort_unstable();
    ids.dedup();
    let mut symbols = HashMap::new();
    let mut st = conn.prepare_cached("SELECT name, kind FROM symbols WHERE id = ?1")?;
    for sym in ids {
        if let Ok((name, kind)) =
            st.query_row([sym], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u8>(1)?)))
        {
            symbols.insert(sym, (name, Kind::from_u8(kind)));
        }
    }
    let symbol = conn
        .query_row(
            "SELECT id FROM symbols WHERE file = ?1 AND kind = ?2",
            params![id, Kind::File as u8],
            |r| r.get(0),
        )
        .ok();
    let view = FileView {
        id,
        symbol,
        path: relative(&app.root, &path),
        text: String::from_utf8_lossy(&bytes).into_owned(),
        stale,
        refs,
        symbols,
    };
    Ok(serde_json::to_value(view).ok())
}

struct Utf16Offsets(Option<Vec<u32>>);

impl Utf16Offsets {
    fn new(bytes: &[u8]) -> Utf16Offsets {
        if bytes.is_ascii() {
            return Utf16Offsets(None);
        }
        let mut map = Vec::with_capacity(bytes.len() + 1);
        let mut units = 0u32;
        for chunk in bytes.utf8_chunks() {
            for c in chunk.valid().chars() {
                for _ in 0..c.len_utf8() {
                    map.push(units);
                }
                units += c.len_utf16() as u32;
            }
            if !chunk.invalid().is_empty() {
                for _ in chunk.invalid() {
                    map.push(units);
                }
                units += 1;
            }
        }
        map.push(units);
        Utf16Offsets(Some(map))
    }

    fn at(&self, byte: usize) -> usize {
        match &self.0 {
            None => byte,
            Some(map) => map.get(byte).copied().unwrap_or(*map.last().unwrap()) as usize,
        }
    }
}

fn tree(app: &App, conn: &Connection) -> rusqlite::Result<Value> {
    let mut st = conn.prepare(
        "SELECT f.id, s.id, f.path FROM symbols s JOIN files f ON f.id = s.file
         WHERE s.kind = ?1 AND f.shared IS NOT NULL ORDER BY f.path",
    )?;
    let rows = st.query_map([Kind::File as u8], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (file, symbol, path) = r?;
        out.push(json!([file, symbol, relative(&app.root, &path)]));
    }
    Ok(Value::Array(out))
}

fn overview(app: &App, conn: &Connection) -> rusqlite::Result<Value> {
    let mut counts = serde_json::Map::new();
    let mut st = conn
        .prepare("SELECT kind, count(*) FROM symbols WHERE kind NOT IN (?1, ?2) GROUP BY kind")?;
    for r in st.query_map([Kind::Param as u8, Kind::Local as u8], |r| {
        Ok((r.get::<_, u8>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (k, n) = r?;
        counts.insert(
            serde_json::to_value(Kind::from_u8(k))
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned(),
            n.into(),
        );
    }
    let units: i64 = conn.query_row("SELECT count(*) FROM units", [], |r| r.get(0))?;
    let broken: i64 = conn.query_row("SELECT count(*) FROM units WHERE errors > 0", [], |r| {
        r.get(0)
    })?;

    let pick = |sql: &str| -> rusqlite::Result<Vec<Value>> {
        let mut st = conn.prepare(sql)?;
        let rows = st.query_map([], |r| {
            let path = if r.as_ref().column_count()>4 {Some(relative(&app.root,&r.get::<_,String>(4)?))}else{None};
            Ok(json!({ "path":path, "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "kind": Kind::from_u8(r.get(2)?), "n": r.get::<_, i64>(3)? }))
        })?;
        rows.collect()
    };
    let (function, field, external) = (Kind::Function as u8, Kind::Field as u8, flag::EXTERNAL);
    let (call, used) = (EdgeKind::Call as u8, EdgeKind::Use as u8);
    let entry = pick(&format!(
        "SELECT s.id, s.name, s.kind, 0, f.path FROM symbols s JOIN files f ON f.id=s.file
         WHERE s.kind = {function} AND s.name = 'main' AND s.flags & 2 != 0 ORDER BY f.path LIMIT 100"
    ))?;
    let called = pick(&format!(
        "SELECT s.id, s.name, s.kind, count(*) AS c FROM edges e JOIN symbols s ON s.id = e.dst
         WHERE e.kind = {call} AND s.flags & {external} = 0
         GROUP BY e.dst ORDER BY c DESC LIMIT 15"
    ))?;
    let types = pick(&format!(
        "SELECT p.id, p.name, p.kind, count(DISTINCT e.src) AS c FROM edges e
         JOIN symbols f ON f.id = e.dst JOIN symbols p ON p.id = f.parent
         WHERE e.kind = {used} AND f.kind = {field} AND p.name != '' AND p.flags & {external} = 0
         GROUP BY p.id ORDER BY c DESC LIMIT 15"
    ))?;
    Ok(json!({
        "root": app.root.display().to_string(),
        "name": app.root.file_name().map(|n| n.to_string_lossy().into_owned()),
        "counts": counts,
        "units": units,
        "broken": broken,
        "entry": entry,
        "called": called,
        "types": types,
    }))
}

fn to_json<T: Serialize>(v: &T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("static header")
}

fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
