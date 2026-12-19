use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub struct Unit {
    pub file: PathBuf,
    pub args: Vec<String>,
}

#[derive(Deserialize)]
struct Entry {
    directory: PathBuf,
    file: PathBuf,
    #[serde(default)]
    arguments: Option<Vec<String>>,
    #[serde(default)]
    command: Option<String>,
}

pub fn find(root: &Path) -> Option<PathBuf> {
    ["compile_commands.json", "build/compile_commands.json"]
        .iter()
        .map(|p| root.join(p))
        .find(|p| p.is_file())
}

pub fn load(path: &Path) -> io::Result<Vec<Unit>> {
    let text = fs::read_to_string(path)?;
    let entries: Vec<Entry> =
        serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let mut seen = BTreeSet::new();
    let mut units = Vec::new();
    for e in entries {
        let file = absolute(&e.directory, &e.file);
        if !is_c_source(&file) || !seen.insert(file.clone()) {
            continue;
        }
        let raw = match (e.arguments, e.command) {
            (Some(a), _) => a,
            (None, Some(c)) => split_command(&c),
            (None, None) => continue,
        };
        units.push(Unit {
            args: sanitize(&raw, &e.directory),
            file,
        });
    }
    Ok(units)
}

/// Without a compilation database: every .c file under the root, with every
/// directory that holds a header on the include path. Crude, but it gets
/// small projects like xv6 to parse without a build.
pub fn guess(root: &Path) -> Vec<Unit> {
    let mut sources = Vec::new();
    let mut header_dirs = BTreeSet::new();
    walk(
        root,
        &mut |p| match p.extension().and_then(|e| e.to_str()) {
            Some("c") => sources.push(p.to_path_buf()),
            Some("h") => {
                if let Some(d) = p.parent() {
                    header_dirs.insert(d.to_path_buf());
                }
            }
            _ => {}
        },
    );
    sources.sort();

    // Header directories go in as -iquote, so a project's own fcntl.h does not
    // shadow the system one for files that include <fcntl.h>. No builtins either:
    // kernels routinely define their own log() or printf().
    let mut args = vec![
        "-xc".to_string(),
        "-fno-builtin".to_string(),
        format!("-I{}", root.display()),
    ];
    // Avoid copying thousands of speculative include directories into
    // every command on large trees. Real builds need their compilation DB.
    if header_dirs.len() > 128 {
        eprintln!(
            "many header directories, limiting guessed paths to the root and include/. Supply compile_commands.json for accurate results"
        );
        header_dirs.retain(|p| p == root || p == &root.join("include"));
    }
    args.extend(
        header_dirs
            .iter()
            .map(|d| format!("-iquote{}", d.display())),
    );
    args.extend(defaults());
    sources
        .into_iter()
        .map(|file| Unit {
            file,
            args: args.clone(),
        })
        .collect()
}

fn walk(dir: &Path, f: &mut dyn FnMut(&Path)) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name();
        let name = name.to_string_lossy();
        let Ok(ty) = e.file_type() else { continue };
        if ty.is_dir() {
            if !name.starts_with('.') && name != "node_modules" && name != "target" {
                walk(&path, f);
            }
        } else if ty.is_file() {
            f(&path);
        }
    }
}

fn is_c_source(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "c")
}

fn absolute(dir: &Path, p: &Path) -> PathBuf {
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        dir.join(p)
    };
    canonical(&joined).unwrap_or(joined)
}

/// `Path::canonicalize`, except that on Windows it keeps `C:\...` rather
/// than `\\?\C:\...`, which never prefixes the paths clang reports.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let p = path.canonicalize()?;
    #[cfg(windows)]
    if let Some(plain) = p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if !plain.starts_with(r"UNC\") {
            return Ok(PathBuf::from(plain));
        }
    }
    Ok(p)
}

fn defaults() -> Vec<String> {
    let mut args = ["-w", "-Qunused-arguments", "-ferror-limit=0"]
        .map(String::from)
        .to_vec();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|bin| bin.join("resource")))
        .filter(|p| p.join("include/stddef.h").is_file())
    {
        args.push(format!("-resource-dir={}", dir.display()));
    }
    args
}

/// Keep only what changes how the code is preprocessed and parsed. Build
/// systems pass plenty of flags that a gcc-built project understands and
/// libclang does not; dropping them is cheaper than failing the unit.
pub fn sanitize(raw: &[String], dir: &Path) -> Vec<String> {
    let mut out = vec!["-xc".to_string()];
    let mut it = raw.iter().skip(1).peekable();
    while let Some(a) = it.next() {
        let a = a.as_str();
        let path_flag = [
            "-I",
            "-isystem",
            "-iquote",
            "-idirafter",
            "-include",
            "-imacros",
        ]
        .into_iter()
        .find(|f| a.starts_with(f));

        if let Some(flag) = path_flag {
            let value = if a.len() > flag.len() {
                Some(a[flag.len()..].to_string())
            } else {
                it.next().cloned()
            };
            if let Some(v) = value {
                let v = absolute(dir, Path::new(&v));
                if flag == "-I" {
                    out.push(format!("-I{}", v.display()));
                } else {
                    out.push(flag.to_string());
                    out.push(v.display().to_string());
                }
            }
            continue;
        }

        if a == "-D" || a == "-U" || a == "-target" {
            if let Some(v) = it.next() {
                out.push(a.to_string());
                out.push(v.clone());
            }
            continue;
        }

        if matches!(a, "-o" | "-MF" | "-MT" | "-MQ" | "-x" | "-arch" | "-Xclang") {
            it.next();
            continue;
        }

        let keep = a.starts_with("-D")
            || a.starts_with("-U")
            || a.starts_with("-std=")
            || a.starts_with("--target=")
            || a.starts_with("-march=")
            || a.starts_with("-mcpu=")
            || a.starts_with("-O")
            || a.starts_with("-fno-builtin-")
            || matches!(
                a,
                "-nostdinc"
                    | "-nostdlibinc"
                    | "-ffreestanding"
                    | "-fms-extensions"
                    | "-fplan9-extensions"
                    | "-fno-builtin"
                    | "-funsigned-char"
                    | "-fsigned-char"
                    | "-fshort-wchar"
                    | "-fgnu89-inline"
                    | "-fcommon"
                    | "-fno-common"
                    | "-m32"
                    | "-m64"
                    | "-pthread"
            );
        if keep {
            out.push(a.to_string());
        }
    }
    out.extend(defaults());
    out
}

/// Split a shell command line the way a POSIX shell would for the simple
/// cases compilation databases contain: quotes and backslash escapes.
pub fn split_command(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut chars = cmd.chars();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => {
                if let Some(n) = chars.next() {
                    if !matches!(n, '"' | '\\' | '$' | '`') {
                        cur.push('\\');
                    }
                    cur.push(n);
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                has = true;
            }
            (None, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    has = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_arguments() {
        let got = split_command(r#"cc -DNAME="a b" -I'inc dir' -c x\ y.c"#);
        assert_eq!(got, ["cc", "-DNAME=a b", "-Iinc dir", "-c", "x y.c"]);
    }

    #[test]
    fn sanitize_drops_gcc_only_flags_and_absolutizes_includes() {
        let raw: Vec<String> = "gcc -O2 -Wall -mrecord-mcount -fconserve-stack -Iinclude -isystem sys -D FOO=1 -DBAR -o x.o -c x.c"
            .split(' ')
            .map(String::from)
            .collect();
        let dir = Path::new("/src");
        let got = sanitize(&raw, dir);
        let include = dir.join("include").display().to_string();
        let sys = dir.join("sys").display().to_string();
        assert_eq!(
            got[..8],
            [
                "-xc".to_string(),
                "-O2".to_string(),
                format!("-I{include}"),
                "-isystem".to_string(),
                sys,
                "-D".to_string(),
                "FOO=1".to_string(),
                "-DBAR".to_string()
            ]
        );
        assert!(
            !got.iter()
                .any(|a| a.contains("mcount") || a.contains("conserve") || a == "x.c")
        );
    }
}
