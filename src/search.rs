use std::collections::HashSet;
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
    pub id: i64,
    pub name: &'a str,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
}

pub struct Names {
    entries: Vec<Entry>,
}

impl Names {
    pub fn load(conn: &Connection, root: &Path) -> Result<Names> {
        Self::select(conn, root, None)
    }

    pub fn select(conn: &Connection, root: &Path, ids: Option<&[i64]>) -> Result<Names> {
        let mut sql = String::from(
            "SELECT s.id, s.name, s.kind, p.name, f.path, s.line, s.flags
             FROM symbols s
             LEFT JOIN symbols p ON p.id = s.parent
             LEFT JOIN files f ON f.id = s.file
             WHERE s.name != '' AND s.kind NOT IN (?1, ?2)",
        );
        let mut args = vec![
            rusqlite::types::Value::from(Kind::Param as u8),
            (Kind::Local as u8).into(),
        ];
        if let Some(ids) = ids {
            sql.push_str(" AND s.id IN (SELECT value FROM json_each(?3))");
            args.push(serde_json::to_string(ids).unwrap().into());
        }
        let mut st = conn.prepare(&sql)?;
        let rows = st.query_map(rusqlite::params_from_iter(args), |r| {
            let name: String = r.get(1)?;
            let path: Option<String> = r.get(4)?;
            let flags: u8 = r.get(6)?;
            Ok(Entry {
                id: r.get(0)?,
                lower: name.to_lowercase(),
                name,
                kind: Kind::from_u8(r.get(2)?),
                parent: r.get(3)?,
                path: path.map(|p| crate::query::relative(root, &p)),
                line: r.get(5)?,
                external: flags & flag::EXTERNAL != 0,
            })
        })?;
        Ok(Names {
            entries: rows.collect::<Result<_>>()?,
        })
    }

    pub fn replace(&mut self, changed: Vec<i64>, next: Names) {
        let ids: HashSet<_> = changed.into_iter().collect();
        self.entries.retain(|e| !ids.contains(&e.id));
        self.entries.extend(next.entries);
    }

    pub fn search(&self, query: &str, limit: usize, kinds: &[Kind]) -> Vec<Hit<'_>> {
        let query = query.trim();
        if query.is_empty() || limit == 0 {
            return Vec::new();
        }
        let query = query.replace("->", ".");
        let (scope, needle) = match query.rsplit_once(['.', ':']) {
            Some((s, n)) if !s.is_empty() => (Some(s.trim_end_matches(':').to_lowercase()), n),
            _ => (None, query.as_str()),
        };
        let lower = needle.to_lowercase();

        let mut scored: Vec<(u32, usize)> = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            if !kinds.is_empty() && !kinds.contains(&e.kind) {
                continue;
            }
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
        let rank = |&(score, i): &(u32, usize)| {
            let entry = &self.entries[i];
            (score, entry.name.len(), &entry.name, &entry.path, entry.id)
        };
        if scored.len() > limit {
            scored.select_nth_unstable_by_key(limit, rank);
            scored.truncate(limit);
        }
        scored.sort_unstable_by_key(rank);
        scored
            .into_iter()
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
