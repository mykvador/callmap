use std::fmt::Write;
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

    let mut files = Vec::new();
    collect(&web, &mut files);
    files.sort();

    let mut out = String::from(
        "pub fn get(name: &str) -> Option<(&'static [u8], &'static str)> {\n    match name {\n",
    );
    for path in &files {
        let rel = path
            .strip_prefix(&web)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let mime = SHIPPED.iter().find(|(e, _)| *e == ext).unwrap().1;
        writeln!(
            out,
            "        {rel:?} => Some((include_bytes!({:?}), {mime:?})),",
            path.display()
        )
        .unwrap();
    }
    out.push_str("        _ => None,\n    }\n}\n");

    let dest = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("assets.rs");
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
            if SHIPPED.iter().any(|(e, _)| *e == ext) {
                out.push(path);
            }
        }
    }
}
