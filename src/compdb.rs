use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

mod cmake;
mod generate;
pub use generate::Generate;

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
    output: Option<String>,
}

pub fn find(root: &Path) -> Option<PathBuf> {
    ["compile_commands.json", "build/compile_commands.json"]
        .iter()
        .map(|p| root.join(p))
        .find(|p| p.is_file())
}

pub struct Database {
    path: PathBuf,
    text: String,
    target: Option<cmake::Selection>,
}

impl Database {
    pub fn read(path: &Path) -> io::Result<Self> {
        let path = canonical(path)?;
        let text = fs::read_to_string(&path)?;
        Ok(Self {
            path,
            text,
            target: None,
        })
    }

    pub fn select(mut self, name: Option<&str>) -> io::Result<Self> {
        self.target = name
            .map(|name| cmake::Selection::new(&self.path, name))
            .transpose()?;
        Ok(self)
    }

    pub fn key(&self, root: &Path) -> String {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        (root, &self.path, &self.text, defaults()).hash(&mut hash);
        if let Some(target) = &self.target {
            target.hash(&mut hash);
        }
        format!("1:{:016x}", hash.finish())
    }

    pub fn units(&self) -> io::Result<Vec<Unit>> {
        let entries: Vec<Entry> = serde_json::from_str(&self.text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        let base = self.path.parent().unwrap_or(Path::new("."));
        let entries = match &self.target {
            Some(scope) => scope.filter(base, entries)?,
            None => entries,
        };
        let mut flags = Flags::new();
        let mut seen = BTreeSet::new();
        let mut units = Vec::new();
        for e in entries {
            if !is_c_source(&e.file) {
                continue;
            }
            let dir = base.join(e.directory);
            let raw = e
                .arguments
                .filter(|args| !args.is_empty())
                .or_else(|| e.command.as_deref().map(split_command))
                .unwrap_or_default();
            if raw.is_empty() {
                continue;
            }
            let file = absolute(&dir, &e.file);
            if seen.insert(file.clone()) {
                units.push(Unit {
                    args: flags.sanitize(&raw, &dir),
                    file,
                });
            }
        }
        Ok(units)
    }
}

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

    let mut args = vec![
        "-xc".to_string(),
        "-fno-builtin".to_string(),
        format!("-I{}", root.display()),
    ];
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

fn is_msvc(compiler: &str) -> bool {
    let name = compiler.rsplit(['/', '\\']).next().unwrap_or("");
    ["cl", "cl.exe", "clang-cl", "clang-cl.exe"]
        .iter()
        .any(|n| n.eq_ignore_ascii_case(name))
}

fn msvc_flag(arg: &str) -> String {
    for (flag, replacement) in [
        ("/external:I", "-isystem"),
        ("/I", "-I"),
        ("/D", "-D"),
        ("/U", "-U"),
        ("/FI", "-include"),
        ("/std:c", "-std=c"),
    ] {
        if let Some(value) = arg.strip_prefix(flag) {
            return format!("{replacement}{value}");
        }
    }
    arg.to_owned()
}

struct Flags {
    paths: HashMap<PathBuf, String>,
    defaults: Vec<String>,
}

impl Flags {
    fn new() -> Self {
        Self {
            paths: HashMap::new(),
            defaults: defaults(),
        }
    }

    fn path(&mut self, dir: &Path, value: &str) -> &str {
        self.paths
            .entry(dir.join(value))
            .or_insert_with_key(|p| canonical(p).as_deref().unwrap_or(p).display().to_string())
    }

    fn sanitize(&mut self, raw: &[String], dir: &Path) -> Vec<String> {
        let mut out = vec!["-xc".to_string()];
        let msvc = raw.first().is_some_and(|s| is_msvc(s));
        let mut it = raw.iter().skip(1);
        while let Some(a) = it.next() {
            if msvc && a == "/link" {
                break;
            }
            let converted;
            let a = if msvc && a.starts_with('/') {
                converted = msvc_flag(a);
                converted.as_str()
            } else {
                a.as_str()
            };
            if matches!(
                a,
                "-o" | "-MF" | "-MT" | "-MQ" | "-x" | "-Xclang" | "-include-pch"
            ) {
                it.next();
                continue;
            }
            let sysroot = match a {
                "--sysroot" => it.next().map(String::as_str),
                _ => a.strip_prefix("--sysroot="),
            };
            if let Some(value) = sysroot {
                let root = self.path(dir, value);
                out.push(format!("--sysroot={root}"));
                continue;
            }
            let path_flag = [
                "-I",
                "-isystem",
                "-isysroot",
                "-iquote",
                "-idirafter",
                "-include",
                "-imacros",
            ]
            .into_iter()
            .find(|f| a.starts_with(f));

            if let Some(flag) = path_flag {
                let value = if a.len() > flag.len() {
                    Some(&a[flag.len()..])
                } else {
                    it.next().map(String::as_str)
                };
                if let Some(v) = value {
                    let path = self.path(dir, v);
                    if flag == "-I" {
                        out.push(format!("-I{path}"));
                    } else {
                        out.push(flag.to_string());
                        out.push(path.to_owned());
                    }
                }
                continue;
            }

            if matches!(a, "-D" | "-U" | "-target" | "--target" | "-arch") {
                if let Some(v) = it.next() {
                    out.push(a.to_string());
                    out.push(v.clone());
                }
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
        out.extend_from_slice(&self.defaults);
        out
    }
}

fn split_command(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let windows = cmd.contains(":\\") || cmd.split_whitespace().next().is_some_and(is_msvc);
    let mut chars = cmd.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        if windows && c == '\\' {
            let mut count = 1;
            while chars.next_if_eq(&'\\').is_some() {
                count += 1;
            }
            if chars.peek() == Some(&'"') {
                cur.extend(std::iter::repeat_n('\\', count / 2));
                if count % 2 == 1 {
                    cur.push(chars.next().unwrap());
                }
            } else {
                cur.extend(std::iter::repeat_n('\\', count));
            }
            has = true;
            continue;
        }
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
            (None, '\'') if windows => cur.push(c),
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
    fn windows_commands_preserve_backslashes_defines_and_include_directories() {
        let args = split_command(
            r#""D:\Build Tools\CL.exe" /DX=42 /UFOO /Iinc\lib /I"some dir" /std:c17 /Fobuild\ /c test.c"#,
        );
        assert_eq!(args[0], r"D:\Build Tools\CL.exe");
        assert_eq!(args[6], "/Fobuild\\");
        let dir = Path::new("project");
        let flags = Flags::new().sanitize(&args, dir);
        assert_eq!(&flags[..3], ["-xc", "-DX=42", "-UFOO"]);
        assert_eq!(flags[3], format!("-I{}", dir.join(r"inc\lib").display()));
        assert_eq!(flags[4], format!("-I{}", dir.join("some dir").display()));
        assert_eq!(flags[5], "-std=c17");
    }

    #[test]
    fn keeps_cross_build_options_and_ignores_precompiled_headers() {
        let args = split_command(
            "cc --sysroot=sdk -target arm64-apple-darwin -arch arm64 -include-pch pch.h -isysroot osx /Users/joe/main.c",
        );
        let dir = Path::new("project");
        let flags = Flags::new().sanitize(&args, dir);
        assert_eq!(flags[1], format!("--sysroot={}", dir.join("sdk").display()));
        assert_eq!(
            &flags[2..7],
            [
                "-target",
                "arm64-apple-darwin",
                "-arch",
                "arm64",
                "-isysroot"
            ]
        );
        assert_eq!(Path::new(&flags[7]), dir.join("osx"));
        assert!(!flags.iter().any(|s| s.contains("pch") || s.contains("joe")));
    }

    #[test]
    fn sanitize_drops_gcc_only_flags_and_absolutizes_includes() {
        let raw: Vec<String> = "gcc -O2 -Wall -mrecord-mcount -fconserve-stack -Iinclude -isystem sys -D FOO=1 -DBAR -o x.o -c x.c"
            .split(' ')
            .map(String::from)
            .collect();
        let dir = Path::new("/src");
        let got = Flags::new().sanitize(&raw, dir);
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
