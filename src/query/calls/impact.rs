use serde::Serialize;
use std::collections::{HashMap, HashSet};

use super::access::{Access, AccessSite, Users};
use super::arguments::State;
use super::{Query, Sym, Walk};
use crate::{db::Result, model::Kind};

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<AccessSite>,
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
        access: Access,
    ) -> Result<Option<Impact>> {
        let Some(symbol) = self.sym(id)? else {
            return Ok(None);
        };
        let accessors = match symbol.kind {
            Kind::Function if access == Access::Any => Users::new(),
            Kind::Global | Kind::Field => self.accessors(id, access)?,
            _ => return Ok(None),
        };
        let depth = depth.clamp(1, 12);
        let mut walk = Walk::new(self, indirect);
        let mut reported = HashSet::from([id]);
        let mut visited = HashSet::from([State::new(id)]);
        let mut frontier = vec![(State::new(id), false)];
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
                let mut visit = |src: State, via, roles| {
                    if visited.contains(&src) {
                        return;
                    }
                    if visited.len() + layer.len() > MAX_REACHED {
                        limited = true;
                        return;
                    }
                    let maybe = uncertain || via;
                    let row = layer.entry(src).or_insert((dst.id, maybe, 0));
                    if !maybe && row.1 {
                        *row = (dst.id, false, roles);
                    }
                    row.2 |= roles;
                };
                if i == 0 && symbol.kind != Kind::Function {
                    for (&src, user) in &accessors {
                        visit(State::new(src), false, user.roles);
                    }
                } else {
                    for edge in walk.incoming(dst)? {
                        visit(edge.node, edge.via.is_some(), 0);
                    }
                }
                if limited {
                    break;
                }
            }
            frontier = Vec::new();
            let mut ordered: Vec<_> = layer.into_iter().collect();
            ordered.sort_unstable_by_key(|(node, (_, possible, _))| (*possible, *node));
            for (node, (next, maybe, roles)) in ordered {
                visited.insert(node);
                frontier.push((node, maybe));
                let src = node.id;
                if !reported.insert(src) {
                    continue;
                }
                let Some(sym) = self.sym(src)? else {
                    continue;
                };
                if sym.kind != Kind::Function {
                    continue;
                }
                *level += 1;
                possible += usize::from(maybe);
                if let Some(file) = sym.file {
                    files.insert(file);
                }
                if filter.is_empty()
                    || sym.name.to_lowercase().contains(&filter)
                    || sym
                        .path
                        .as_ref()
                        .is_some_and(|p| p.to_lowercase().contains(&filter))
                {
                    rows.push(Caller {
                        site: accessors.get(&src).map(|user| user.first),
                        sym,
                        depth: i + 1,
                        next,
                        possible: maybe,
                        roles,
                    });
                }
            }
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
            total: reported.len() - 1,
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
