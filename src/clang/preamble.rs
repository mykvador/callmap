use std::ffi::CString;
use std::path::{Path, PathBuf};

use clang_sys::*;
#[cfg(not(unix))]
use tempfile::NamedTempFile;

use super::{Index, Library, Tu};

pub struct HeaderCache {
    lib: Library,
    ready: Option<Preamble>,
    pending: Option<std::thread::JoinHandle<Option<Preamble>>>,
    discard: bool,
}

impl HeaderCache {
    pub fn new(lib: Library) -> Self {
        Self {
            lib,
            ready: None,
            pending: None,
            discard: false,
        }
    }

    pub fn clear(&mut self) {
        self.ready = None;
        self.discard = self.pending.is_some();
    }

    fn collect(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let result = pending.join().ok().flatten();
        if !std::mem::take(&mut self.discard) {
            self.ready = result;
        }
    }

    fn poll(&mut self) {
        if self.pending.as_ref().is_some_and(|p| p.is_finished()) {
            self.collect();
        }
    }

    pub fn prepare(&mut self, file: &Path, args: &[String], source: &[u8]) {
        self.poll();
        if self.pending.is_some()
            || self
                .ready
                .as_ref()
                .is_some_and(|p| p.matches(file, args, source))
        {
            return;
        }
        let Some(prefix) = Preamble::prefix(source) else {
            return;
        };
        let file = file.to_path_buf();
        let args = args.to_vec();
        let lib = self.lib.clone();
        self.pending = std::thread::Builder::new()
            .name("callmap-headers".into())
            .spawn(move || {
                super::attach(&lib);
                Preamble::build(&file, &args, prefix)
            })
            .ok();
    }

    pub fn parse(&mut self, index: &Index, file: &Path, args: &[String]) -> Option<Tu> {
        let source = std::fs::read(file).ok()?;
        self.poll();
        if let Some(preamble) = self
            .ready
            .as_ref()
            .filter(|p| p.matches(file, args, &source))
        {
            if let Some(tu) = preamble.parse(index, file, args, &source) {
                return Some(tu);
            }
            self.ready = None;
        }
        let tu = index.parse(file, args).ok()?;
        self.prepare(file, args, &source);
        Some(tu)
    }

    #[cfg(test)]
    pub fn wait(&mut self) -> Option<PathBuf> {
        self.collect();
        self.ready.as_ref().map(|p| p.path().to_owned())
    }
}

struct Preamble {
    file: PathBuf,
    args: Vec<String>,
    prefix: Vec<u8>,
    #[cfg(any(unix, windows))]
    _cleanup: std::fs::File,
    #[cfg(unix)]
    header: PathBuf,
    #[cfg(not(unix))]
    header: NamedTempFile,
}

impl Preamble {
    fn path(&self) -> &Path {
        self.header.as_ref()
    }

    fn matches(&self, file: &Path, args: &[String], source: &[u8]) -> bool {
        self.file == file && self.args == args && source.starts_with(&self.prefix)
    }

    fn build(file: &Path, args: &[String], prefix: Vec<u8>) -> Option<Self> {
        let mut flags = args.to_vec();
        flags.extend(["-x".into(), "c-header".into()]);
        let index = Index::new();
        let unit = index
            .parse_with(
                file,
                &flags,
                Some(&prefix),
                CXTranslationUnit_ForSerialization,
            )
            .ok()?;
        if unit.diagnostics().errors != 0 {
            return None;
        }
        let header = tempfile::Builder::new()
            .prefix("callmap-")
            .suffix(".pch")
            .tempfile()
            .ok()?;
        let path = CString::new(header.path().to_str()?).ok()?;
        let rc = unsafe {
            clang_saveTranslationUnit(unit.0, path.as_ptr(), clang_defaultSaveOptions(unit.0))
        };
        if rc != CXSaveError_None {
            return None;
        }
        #[cfg(unix)]
        let (header, cleanup) = {
            use std::os::fd::AsRawFd;
            let file = std::fs::File::open(header.path()).ok()?;
            let dir = if cfg!(target_os = "linux") {
                "/proc/self/fd"
            } else {
                "/dev/fd"
            };
            let path = Path::new(dir).join(file.as_raw_fd().to_string());
            header.close().ok()?;
            if !path.exists() {
                return None;
            }
            (path, file)
        };
        #[cfg(windows)]
        let cleanup = {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
            std::fs::File::options()
                .read(true)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                .open(header.path())
                .ok()?
        };
        Some(Self {
            #[cfg(any(unix, windows))]
            _cleanup: cleanup,
            file: file.to_path_buf(),
            args: args.to_vec(),
            prefix,
            header,
        })
    }

    fn parse(&self, index: &Index, file: &Path, args: &[String], source: &[u8]) -> Option<Tu> {
        let mut flags = args.to_vec();
        flags.extend([
            "-include-pch".into(),
            self.path().to_str()?.into(),
            "-Xclang".into(),
            format!("-preamble-bytes={},1", self.prefix.len()),
        ]);
        let unit = index.parse_with(file, &flags, Some(source), 0).ok()?;
        (unit.diagnostics().errors == 0).then_some(unit)
    }

    fn prefix(source: &[u8]) -> Option<Vec<u8>> {
        let mut offset = 0;
        let mut end = 0;
        let mut includes = 0;
        let mut comment = false;
        for line in source.split_inclusive(|&c| c == b'\n') {
            if !line.ends_with(b"\n") || line.trim_ascii_end().ends_with(b"\\") {
                break;
            }
            offset += line.len();
            let mut rest = line.trim_ascii();
            if let Some(text) = rest.strip_prefix(b"/*") {
                comment = true;
                rest = text;
            }
            if comment {
                let Some(pos) = rest.windows(2).position(|s| s == b"*/") else {
                    continue;
                };
                comment = false;
                rest = rest[pos + 2..].trim_ascii_start();
            }
            if rest.is_empty() || rest.starts_with(b"//") {
                continue;
            }
            let Some(directive) = rest.strip_prefix(b"#") else {
                break;
            };
            let directive = directive.trim_ascii_start();
            if directive.starts_with(b"include") {
                includes += 1;
                end = offset;
            } else if !directive.starts_with(b"define") && !directive.starts_with(b"undef") {
                break;
            }
        }
        (includes >= 4).then(|| source[..end].to_vec())
    }
}
