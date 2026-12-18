use std::path::Path;

use rusqlite::Connection;
use serde::Serialize;

use crate::db::Result;
use crate::model::{Kind, flag};

struct Entry {
    id: i64,
    name: String,
    lower: String,
    kind: Kind,
    parent: Option<String>,
    path: Option<String>,
    line: Option<i64>,
    external: bool,
}

#[derive(Serialize)]
pub struct Hit<'a> {
    id: i64,
    name: &'a str,
    kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<i64>,
}

/// Name lookup over every symbol worth jumping to, held in memory. A linear
/// scan over half a million names is a few milliseconds, which beats keeping
/// a fuzzy index in sync.
pub struct Names {
    entries: Vec<Entry>,
}

impl Names {
    pub fn load(conn: &Connection, root: &Path) -> Result<Names> {
        let mut st = conn.prepare(
            "SELECT s.id, s.name, s.kind, p.name, f.path, s.line, s.flags
             FROM symbols s
             LEFT JOIN symbols p ON p.id = s.parent
             LEFT JOIN files f ON f.id = s.file
             WHERE s.name != '' AND s.kind NOT IN (?1, ?2)",
        )?;
        let rows = st.query_map([Kind::Param as u8, Kind::Local as u8], |r| {
            let name: String = r.get(1)?;
            let path: Option<String> = r.get(4)?;
            let flags: u8 = r.get(6)?;
            Ok(Entry {
                id: r.get(0)?,
                lower: name.to_lowercase(),
                name,
                kind: Kind::from_u8(r.get(2)?),
                parent: r.get(3)?,
                path: path.map(|p| {
                    Path::new(&p)
                        .strip_prefix(root)
                        .map_or(p.clone(), |r| r.display().to_string())
                }),
                line: r.get(5)?,
                external: flags & flag::EXTERNAL != 0,
            })
        })?;
        let mut entries = rows.collect::<Result<Vec<_>>>()?;
        entries.sort_by(|a, b| {
            a.name
                .len()
                .cmp(&b.name.len())
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(Names { entries })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<Hit<'_>> {
        let query = query.trim();
        if query.is_empty() {
            return Vec::new();
        }
        // "ops.open" or "ops::open" narrows to a member of a struct.
        let (scope, needle) = match query.rsplit_once(['.', ':']) {
            Some((s, n)) if !s.is_empty() => (Some(s.trim_end_matches(':').to_lowercase()), n),
            _ => (None, query),
        };
        let lower = needle.to_lowercase();

        let mut scored: Vec<(u32, usize)> = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            if let Some(scope) = &scope {
                match &e.parent {
                    Some(p) if p.to_lowercase().starts_with(scope.as_str()) => {}
                    _ => continue,
                }
            }
            let Some(mut score) = score(&e.name, &e.lower, needle, &lower) else {
                continue;
            };
            score = score * 16 + kind_rank(e.kind);
            if e.external {
                score += 8;
            }
            scored.push((score, i));
        }
        // Entries are pre-sorted by length, so a stable sort keeps short names first.
        scored.sort_by_key(|&(s, _)| s);
        scored
            .into_iter()
            .take(limit)
            .map(|(_, i)| {
                let e = &self.entries[i];
                Hit {
                    id: e.id,
                    name: &e.name,
                    kind: e.kind,
                    parent: e.parent.as_deref(),
                    path: e.path.as_deref(),
                    line: e.line,
                }
            })
            .collect()
    }
}

fn kind_rank(k: Kind) -> u32 {
    match k {
        Kind::Function => 0,
        Kind::Struct | Kind::Union | Kind::Typedef => 1,
        Kind::Macro | Kind::Global => 2,
        Kind::Enum | Kind::Enumerator => 3,
        Kind::Field => 4,
        Kind::File => 5,
        Kind::Param | Kind::Local => 6,
    }
}

/// Lower is better; None means no match. Exact beats prefix beats a match
/// at word boundaries (`dev_op` for `device_open`) beats a plain substring.
fn score(name: &str, lower: &str, query: &str, query_lower: &str) -> Option<u32> {
    if name == query {
        return Some(0);
    }
    if lower == query_lower {
        return Some(1);
    }
    if name.starts_with(query) {
        return Some(2);
    }
    if lower.starts_with(query_lower) {
        return Some(3);
    }
    if boundary_match(lower, query_lower) {
        return Some(4);
    }
    if let Some(pos) = lower.find(query_lower) {
        return Some(
            if pos > 0 && !lower.as_bytes()[pos - 1].is_ascii_alphanumeric() {
                5
            } else {
                6
            },
        );
    }
    subsequence_gaps(lower, query_lower).map(|g| 7 + g.min(200))
}

/// Every `_`-separated piece of the query is a prefix of consecutive words
/// of the name, in order.
fn boundary_match(name: &str, query: &str) -> bool {
    let mut words = name.split('_').filter(|w| !w.is_empty());
    'outer: for piece in query.split('_').filter(|p| !p.is_empty()) {
        for w in words.by_ref() {
            if w.starts_with(piece) {
                continue 'outer;
            }
        }
        return false;
    }
    query.contains('_')
}

fn subsequence_gaps(name: &str, query: &str) -> Option<u32> {
    let mut gaps = 0;
    let mut chars = name.chars();
    for q in query.chars() {
        let mut skipped = 0;
        loop {
            match chars.next() {
                Some(c) if c == q => break,
                Some(_) => skipped += 1,
                None => return None,
            }
        }
        gaps += skipped;
    }
    Some(gaps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranking() {
        let s = |n: &str, q: &str| score(n, &n.to_lowercase(), q, &q.to_lowercase());
        assert_eq!(s("open", "open"), Some(0));
        assert!(s("device_open", "dev_op") < s("dev_reopen", "dev_op"));
        assert!(s("kmalloc", "kmal") < s("__kmalloc", "kmal"));
        assert!(s("__kmalloc", "kmal") < s("kmem_alloc", "kmal"));
        assert_eq!(s("kfree", "zz"), None);
    }
}
