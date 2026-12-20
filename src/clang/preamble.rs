use std::ffi::CString;
use std::path::{Path, PathBuf};

use clang_sys::*;
use tempfile::NamedTempFile;

use super::{Index, Tu};

pub struct Preamble {
    file: PathBuf,
    args: Vec<String>,
    prefix: Vec<u8>,
    #[cfg(windows)]
    _cleanup: std::fs::File,
    header: NamedTempFile,
}

impl Preamble {
    #[cfg(test)]
    pub fn path(&self) -> &Path {
        self.header.path()
    }

    pub fn build(file: &Path, args: &[String], prefix: Vec<u8>) -> Option<Self> {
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
            #[cfg(windows)]
            _cleanup: cleanup,
            file: file.to_path_buf(),
            args: args.to_vec(),
            prefix,
            header,
        })
    }

    pub fn parse(&self, index: &Index, file: &Path, args: &[String], source: &[u8]) -> Option<Tu> {
        if self.file != file || self.args != args || !source.starts_with(&self.prefix) {
            return None;
        }
        let mut flags = args.to_vec();
        flags.extend([
            "-include-pch".into(),
            self.header.path().to_str()?.into(),
            "-Xclang".into(),
            format!("-preamble-bytes={},1", self.prefix.len()),
        ]);
        let unit = index.parse_with(file, &flags, Some(source), 0).ok()?;
        (unit.diagnostics().errors == 0).then_some(unit)
    }

    pub fn prefix(source: &[u8]) -> Option<Vec<u8>> {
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
