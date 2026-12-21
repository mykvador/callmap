use std::fmt::Write;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

const SHIPPED: &[(&str, &str)] = &[
    ("html", "text/html; charset=utf-8"),
    ("js", "text/javascript; charset=utf-8"),
    ("css", "text/css; charset=utf-8"),
    ("svg", "image/svg+xml"),
    ("woff2", "font/woff2"),
];

fn main() {
    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
    println!("cargo:rerun-if-changed={}", web.display());

    let output = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let src = web.join("src");
    let modules = output.join("js");
    println!("cargo:rerun-if-changed=scripts/web.mjs");
    let status = std::process::Command::new("node")
        .arg("scripts/web.mjs")
        .arg(&src)
        .arg(&modules)
        .status()
        .expect("install Node.js 24 to build the web interface");
    assert!(status.success(), "failed to build web modules");

    let mut files = Vec::new();
    collect(&web, &mut files);
    files.sort();

    let mut version = DefaultHasher::new();
    let mut page = std::fs::read_to_string(web.join("index.html")).unwrap();
    let mut out = String::from(
        "pub fn get(name: &str) -> Option<(&'static [u8], &'static str)> {\n    match name {\n",
    );
    for source in files {
        let (name, path) = if source.starts_with(&src) {
            let name = source.with_extension("js");
            let file = name.file_name().unwrap();
            (Path::new("js").join(file), modules.join(file))
        } else {
            (source.strip_prefix(&web).unwrap().to_owned(), source)
        };
        let key = name.to_string_lossy().replace('\\', "/");
        if key == "index.html" {
            continue;
        }
        key.hash(&mut version);
        std::fs::read(&path).unwrap().hash(&mut version);
        page = page.replace(&format!("=\"{key}\""), &format!("=\"__STATIC__{key}\""));
        let ext = name.extension().and_then(|e| e.to_str()).unwrap_or("");
        let mime = SHIPPED.iter().find(|(kind, _)| *kind == ext).unwrap().1;
        writeln!(
            out,
            "        {key:?} => Some((include_bytes!({path:?}), {mime:?})),"
        )
        .unwrap();
    }
    let prefix = format!("static/{:016x}/", version.finish());
    let index = output.join("index.html");
    std::fs::write(&index, page.replace("__STATIC__", &prefix)).unwrap();
    writeln!(
        out,
        "        \"index.html\" => Some((include_bytes!({index:?}), \"text/html; charset=utf-8\")),"
    )
    .unwrap();
    out.push_str("        _ => None,\n    }\n}\n");
    writeln!(out, "pub const PREFIX: &str = {prefix:?};").unwrap();

    let dest = output.join("assets.rs");
    std::fs::write(dest, out).unwrap();
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name();
        if name.to_string_lossy().starts_with('.') || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            println!("cargo:rerun-if-changed={}", path.display());
            collect(&path, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if ext == "ts" || SHIPPED.iter().any(|(e, _)| *e == ext) {
                out.push(path);
            }
        }
    }
}
