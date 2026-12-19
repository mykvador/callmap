use serde::Serialize;
use std::collections::{HashMap, HashSet};

use super::{Query, Sym, Walk};
use crate::{
    db::Result,
    model::{EdgeKind, Kind, role},
};

const MAX_REACHED: usize = 50_000;
const MAX_ROWS: usize = 500;

#[derive(Serialize)]
pub struct Impact {
    pub symbol: Sym,
    pub depth: usize,
    pub total: usize,
    pub immediate: usize,
    pub possible: usize,
    pub files: usize,
    pub levels: Vec<usize>,
    pub limited: bool,
    pub matches: usize,
    pub rows: Vec<Caller>,
}

#[derive(Serialize)]
pub struct Caller {
    pub sym: Sym,
    pub depth: usize,
    pub next: i64,
    pub possible: bool,
    pub roles: u16,
}

impl Query<'_> {
    pub fn impact(
        &self,
        id: i64,
        depth: usize,
        indirect: bool,
        filter: &str,
        offset: usize,
    ) -> Result<Option<Impact>> {
        let Some(symbol) = self.sym(id)? else {
            return Ok(None);
        };
        if !matches!(symbol.kind, Kind::Function | Kind::Field | Kind::Global) {
            return Ok(None);
        }
        let depth = depth.clamp(1, 12);
        let mut walk = Walk::new(self, indirect);
        let mut visited = HashSet::from([id]);
        let mut frontier = vec![(id, false)];
        let mut files = HashSet::new();
        let mut levels = vec![0; depth];
        let mut possible = 0;
        let mut rows = Vec::new();
        let mut limited = false;
        let filter = filter.trim().to_lowercase();
        for (i, level) in levels.iter_mut().enumerate() {
            if frontier.is_empty() || limited {
                break;
            }
            let mut layer = HashMap::new();
            for (dst, uncertain) in frontier {
                let mut visit = |src, via, roles| {
                    if visited.contains(&src) {
                        return;
                    }
                    if visited.len() + layer.len() > MAX_REACHED {
                        limited = true;
                        return;
                    }
                    let maybe = uncertain || via;
                    let row = layer.entry(src).or_insert((dst, maybe, 0));
                    if !maybe && row.1 {
                        *row = (dst, false, roles);
                    }
                    row.2 |= roles;
                };
                if i == 0 && symbol.kind != Kind::Function {
                    for (src, roles, _) in self.edges(id, EdgeKind::Use, true)? {
                        visit(src, false, roles);
                    }
                    for (src, _, _) in self.edges(id, EdgeKind::CallVia, true)? {
                        visit(src, false, role::CALL);
                    }
                } else {
                    for edge in walk.incoming(dst)? {
                        visit(edge.id, edge.via.is_some(), 0);
                    }
                }
                if limited {
                    break;
                }
            }
            frontier = Vec::new();
            for (src, (next, maybe, roles)) in layer {
                let Some(sym) = self.sym(src)? else {
                    continue;
                };
                if sym.kind != Kind::Function {
                    continue;
                }
                visited.insert(src);
                *level += 1;
                possible += usize::from(maybe);
                if let Some(file) = sym.file {
                    files.insert(file);
                }
                frontier.push((src, maybe));
                if filter.is_empty()
                    || sym.name.to_lowercase().contains(&filter)
                    || sym
                        .path
                        .as_ref()
                        .is_some_and(|p| p.to_lowercase().contains(&filter))
                {
                    rows.push(Caller {
                        sym,
                        depth: i + 1,
                        next,
                        possible: maybe,
                        roles,
                    });
                }
            }
            frontier.sort_unstable();
        }
        rows.sort_by(|a, b| {
            (a.depth, a.possible, &a.sym.path, &a.sym.name, a.sym.id).cmp(&(
                b.depth,
                b.possible,
                &b.sym.path,
                &b.sym.name,
                b.sym.id,
            ))
        });
        let matches = rows.len();
        let rows = rows.into_iter().skip(offset).take(MAX_ROWS).collect();
        Ok(Some(Impact {
            symbol,
            depth,
            total: visited.len() - 1,
            immediate: levels[0],
            possible,
            files: files.len(),
            levels,
            limited,
            matches,
            rows,
        }))
    }
}
