use std::collections::HashMap;
use std::io::Cursor;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Value, json};
use tiny_http::{Header, Method, Request, Response, Server};

use crate::db;
use crate::model::{Kind, role};
use crate::query::{Access, PathOptions, Query, read_source, relative};
use crate::search::Names;
use clap::ValueEnum;

mod revisions;
pub use revisions::Revisions;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

pub struct App {
    pub root: PathBuf,
    pub db: PathBuf,
    pub names: Arc<RwLock<Names>>,
    pub revision: Option<Revisions>,
    pub headers: Option<Arc<Mutex<crate::clang::HeaderCache>>>,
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
            headers: None,
        })
    }
}

pub fn bind(host: &str, port: u16) -> Result<(Server, SocketAddr), String> {
    let mut last = String::new();
    for p in port..=port.saturating_add(19) {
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
    let addr = server.server_addr().to_ip().expect("IP listener");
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
                    handle(&app, &conn, addr, req);
                }
            });
        }
    });
}

fn valid_host(addr: SocketAddr, host: &str) -> bool {
    !addr.ip().is_loopback()
        || host.parse::<SocketAddr>() == Ok(addr)
        || host.eq_ignore_ascii_case(&format!("localhost:{}", addr.port()))
        || (addr.port() == 80
            && (host.eq_ignore_ascii_case("localhost") || host == addr.ip().to_string()))
}

fn handle(app: &App, conn: &Connection, addr: SocketAddr, req: Request) {
    let get = |name: &'static str| {
        req.headers()
            .iter()
            .find(|h| h.field.equiv(name))
            .map(|h| h.value.as_str())
    };
    let foreign =
        get("Sec-Fetch-Site").is_some_and(|value| !matches!(value, "same-origin" | "none"));
    if !valid_host(addr, get("Host").unwrap_or_default())
        || (foreign && req.url().starts_with("/api/"))
    {
        let _ = req.respond(Response::empty(403));
        return;
    }
    if *req.method() != Method::Get {
        let _ = req.respond(Response::empty(405));
        return;
    }
    let url = req.url().to_owned();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let q = parse_query(query);

    if path == "/api/revision" {
        if let (Some(revision), Some(since)) =
            (&app.revision, q.get("since").and_then(|v| v.parse().ok()))
        {
            revision.subscribe(since, req);
        } else {
            send_json(req, 200, json!(app.revision.as_ref().map(Revisions::get)));
        }
        return;
    }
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
        send_json(req, status, body);
        return;
    }

    let name = if path == "/" {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    let versioned = name.strip_prefix(assets::PREFIX);
    let asset = versioned.unwrap_or(name);
    let cache = if versioned.is_some() && asset != "index.html" {
        "private, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let resp = match assets::get(asset).or_else(|| {
        (versioned.is_none() && !name.contains('.'))
            .then(|| assets::get("index.html"))
            .flatten()
    }) {
        Some((bytes, mime)) => Response::new(
            200.into(),
            vec![
                header("Content-Type", mime),
                header("Cache-Control", cache),
                header("X-Content-Type-Options", "nosniff"),
                header("Referrer-Policy", "no-referrer"),
                header(
                    "Content-Security-Policy",
                    concat!(
                        "default-src 'self'; img-src 'self' blob: data:; style-src 'self' 'unsafe-inline'; ",
                        "object-src 'none'; base-uri 'none'; frame-ancestors 'none'"
                    ),
                ),
            ],
            Cursor::new(bytes),
            Some(bytes.len()),
            None,
        ),
        None => Response::new(
            404.into(),
            vec![],
            Cursor::new(b"not found".as_slice()),
            Some(9),
            None,
        ),
    };
    let _ = req.respond(resp);
}

fn send_json(req: Request, status: u16, body: Value) {
    let body = serde_json::to_vec(&body).unwrap_or_default();
    let resp = Response::from_data(body)
        .with_status_code(status)
        .with_header(header("Content-Type", "application/json"))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("X-Content-Type-Options", "nosniff"))
        .with_header(header("Cross-Origin-Resource-Policy", "same-origin"));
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
            let (generation, units, broken, target): (String, i64, i64, Option<String>) = conn
                .query_row(
                    "SELECT (SELECT value FROM meta WHERE key='generation'),
                        count(*), count(*) FILTER (WHERE errors>0),
                        (SELECT nullif(value,'') FROM meta WHERE key='cmake_target')
                 FROM units",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .map_err(|e| e.to_string())?;
            Ok(Some(json!({
                "name": app.root.file_name().unwrap_or_default().to_string_lossy(),
                "generation": generation,
                "target":target,
                "units": units,
                "broken": broken,
                "revision": app.revision.as_ref().map(Revisions::get)
            })))
        }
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
        "frames" => {
            let Some(names) = q.get("names") else {
                return Ok(None);
            };
            let names: Vec<_> = names.split(',').collect();
            if names.len() > 128 || names.iter().any(|s| s.is_empty()) {
                return Ok(None);
            }
            let hits = query.frame_candidates(&names).map_err(|e| e.to_string())?;
            Ok(Some(to_json(&hits)?))
        }
        "paths" => {
            let (Some(from), Some(to)) = (id("from"), id("to")) else {
                return Ok(None);
            };
            let ids = |name: &str, limit| {
                q.get(name)
                    .into_iter()
                    .flat_map(|s| s.split(','))
                    .filter(|s| !s.is_empty())
                    .take(limit)
                    .map(|s| s.parse::<i64>().ok())
                    .collect::<Option<Vec<_>>>()
            };
            let exact = id("exact") == Some(1);
            let max = PathOptions::max_via(exact);
            let (Some(avoid), Some(via)) = (ids("avoid", 64), ids("via", max + 1)) else {
                return Ok(None);
            };
            query
                .paths(
                    from,
                    to,
                    PathOptions {
                        indirect: id("indirect") == Some(1),
                        exact,
                        limit: id("limit")
                            .unwrap_or(3)
                            .clamp(1, PathOptions::MAX_ROUTES as i64)
                            as usize,
                        avoid,
                        via,
                        access,
                    },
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
                .sites(
                    src,
                    dst,
                    q.contains_key("holds"),
                    id("target"),
                    id("mask")
                        .and_then(|m| u16::try_from(m).ok())
                        .unwrap_or_default(),
                )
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
        "overview" => query
            .overview()
            .map_err(|e| e.to_string())
            .and_then(|data| to_json(&data).map(Some)),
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
    let Some(bytes) = read_source(&app.root, &path) else {
        return Ok(None);
    };
    let stale = db::stat(&path) != (mtime, size);
    if !stale && path.ends_with(".c") {
        if let Some(headers) = &app.headers {
            crate::watch::prepare(headers, conn, &path, &bytes);
        }
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_requires_the_listener_host_and_port() {
        let addr = "127.0.0.1:7461".parse().unwrap();
        assert!(valid_host(addr, "127.0.0.1:7461"));
        assert!(valid_host(addr, "localhost:7461"));
        assert!(valid_host("[::1]:7461".parse().unwrap(), "[::1]:7461"));
        assert!(!valid_host(addr, "example.com:7461"));
        assert!(!valid_host(addr, "localhost:8000"));
    }

    #[test]
    fn source_files_must_belong_to_the_project() {
        let root =
            crate::compdb::canonical(std::path::Path::new("tests/fixtures/devices")).unwrap();
        assert!(read_source(&root, "main.c").is_some());
        assert!(read_source(&root, "../../index.rs").is_none());
        assert!(read_source(&root, ".").is_none());
    }
}
