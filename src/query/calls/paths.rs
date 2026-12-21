use super::access::{Access, Users};
use super::arguments::{State, Step};
use super::{Binding, Hop, Query, Walk};
use crate::{db::Result, model::Kind};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct PathOptions {
    pub indirect: bool,
    pub exact: bool,
    pub limit: usize,
    pub avoid: Vec<i64>,
    pub via: Vec<i64>,
    pub access: Access,
}

impl PathOptions {
    pub const MAX_ROUTES: usize = 10;

    pub fn max_via(exact: bool) -> usize {
        if exact { 126 } else { 8 }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Cost {
    length: usize,
    indirect: usize,
    extra_sites: Reverse<u64>,
    conditional: usize,
}

impl Cost {
    fn add(self, step: &Step) -> Self {
        let extra = if step.has_conditional {
            0
        } else {
            step.direct_sites.saturating_sub(1)
        };
        Self {
            length: self.length + 1,
            indirect: self.indirect + usize::from(step.via.is_some()),
            extra_sites: Reverse(self.extra_sites.0 + u64::from(extra)),
            conditional: self.conditional + usize::from(step.has_conditional),
        }
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Visit {
    node: State,
    pending: usize,
}

impl Visit {
    fn at(node: State, via: &[i64]) -> Self {
        let matched = usize::from(via.last() == Some(&node.id));
        Self {
            node,
            pending: via.len() - matched,
        }
    }
}

#[derive(Serialize)]
pub struct Routes {
    pub routes: Vec<Vec<Hop>>,
    pub limited: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mismatch: Option<Mismatch>,
}

#[derive(Serialize)]
pub struct Mismatch {
    pub at: usize,
    pub from: String,
    pub to: String,
}

struct Search<'q, 'c> {
    walk: Walk<'q, 'c>,
    next: HashMap<State, Vec<Step>>,
    remaining: usize,
    users: Users,
    exact: bool,
    mismatch: Option<usize>,
}

impl Search<'_, '_> {
    fn direct_calls(&self, at: usize, hop: &mut Hop, target: i64) -> Result<()> {
        let q = self.walk.query;
        let mut stmt = q.conn.prepare_cached(
            "SELECT DISTINCT file, line FROM occurrences
                 WHERE container=?1 AND symbol=?2 AND role & 4 != 0
                 AND (file,line) != (?3,?4) ORDER BY file, line LIMIT 65",
        )?;
        let mut rows = stmt.query(rusqlite::params![hop.sym.id, target, hop.file, hop.line])?;
        while let Some(row) = rows.next()? {
            if hop.bindings.len() == 64 {
                hop.more_bindings = true;
                break;
            }
            let file = row.get(0)?;
            hop.bindings.push(Binding {
                at,
                via: None,
                element: None,
                file,
                line: row.get(1)?,
                path: if hop.file == Some(file) {
                    hop.path.clone().unwrap_or_default()
                } else {
                    q.file_path(file)?
                },
                receiver: None,
                evidence: Vec::new(),
            });
        }
        Ok(())
    }

    fn bindings(&self, chain: &[Step], i: usize, hop: &mut Hop) -> Result<()> {
        if i + 1 >= chain.len() {
            return Ok(());
        }
        let step = chain[i];
        let target = chain[i + 1].node;
        if step.direct_sites > 1 {
            self.direct_calls(i, hop, target.id)?;
        } else if i > 0 && step.via.is_some() && chain[i - 1].passes_argument() {
            self.argument_bindings(chain, i, hop)?;
        }
        if !self.walk.pointers || step.passes_argument() {
            return Ok(());
        }
        let Some(edges) = self.next.get(&target) else {
            return Ok(());
        };
        let mut seen = HashSet::new();
        if let Some(via) = step.via {
            seen.insert((via.file, via.start, via.slot));
        }
        let limit = hop.bindings.len() + 16;
        let q = self.walk.query;
        for &other in edges.iter().filter(|s| s.node == step.node) {
            let Some(site) = other.via else {
                continue;
            };
            if !seen.insert((site.file, site.start, site.slot)) {
                continue;
            }
            if hop.bindings.len() >= limit {
                hop.more_bindings = true;
                break;
            }
            let alt = q.hop(hop.sym.clone(), other, Some(target.id), &chain[..i])?;
            hop.bindings.push(Binding {
                at: i,
                via: alt.via,
                file: site.file,
                line: site.line,
                path: q.file_path(site.file)?,
                receiver: alt.receiver,
                element: alt.element,
                evidence: alt.evidence,
            });
        }
        Ok(())
    }

    fn argument_bindings(&self, chain: &[Step], i: usize, hop: &mut Hop) -> Result<()> {
        let q = self.walk.query;
        let mut prefix = chain[..i].to_vec();
        for at in (0..i).rev() {
            let step = chain[at];
            if !step.passes_argument() {
                break;
            }
            let next = chain[at + 1].node;
            let Some(candidates) = self.next.get(&next) else {
                continue;
            };
            for &other in candidates.iter().filter(|s| step.other_binding(**s)) {
                if hop.bindings.len() == 16 {
                    hop.more_bindings = true;
                    return Ok(());
                }
                let Some((file, line)) = other.call_location(q, next.id)? else {
                    continue;
                };
                prefix[at] = other;
                let alt = q.hop(
                    hop.sym.clone(),
                    chain[i],
                    Some(chain[i + 1].node.id),
                    &prefix,
                )?;
                prefix[at] = step;
                if alt.evidence.is_empty() {
                    continue;
                }
                hop.bindings.push(Binding {
                    at,
                    via: None,
                    element: None,
                    file,
                    line,
                    path: q.file_path(file)?,
                    receiver: alt.receiver,
                    evidence: alt.evidence,
                });
            }
        }
        Ok(())
    }

    fn shortest(
        &mut self,
        start: Step,
        end: i64,
        avoid: &HashSet<i64>,
        skip: &HashSet<i64>,
        via: &[i64],
    ) -> Result<Option<Vec<Step>>> {
        if avoid.contains(&start.node.id) || avoid.contains(&end) {
            return Ok(None);
        }
        let origin = Visit::at(start.node, via);
        let mut frontier = vec![origin];
        let mut parent = HashMap::from([(origin, (origin, start))]);
        let mut distance = HashMap::from([(origin, Cost::default())]);
        while !frontier.is_empty() {
            if let Some(&found) = frontier
                .iter()
                .filter(|s| s.node.id == end && s.pending == 0)
                .min_by_key(|s| distance[s])
            {
                let mut node = found;
                let mut path = Vec::new();
                loop {
                    let (next, step) = parent[&node];
                    path.push(step);
                    if node == origin {
                        break;
                    }
                    node = next;
                }
                path.reverse();
                return Ok(Some(path));
            }
            let mut layer = Vec::new();
            let pending = frontier[0].pending;
            for node in frontier {
                if self.remaining == 0 {
                    return Ok(None);
                }
                let edges = match self.next.entry(node.node) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(self.walk.incoming(node.node)?)
                    }
                };
                self.remaining = self.remaining.saturating_sub(1 + edges.len());
                for &step in edges.iter() {
                    let src = Visit::at(step.node, &via[..node.pending]);
                    if self.exact && src.pending == node.pending {
                        continue;
                    }
                    if avoid.contains(&step.node.id)
                        || (node == origin && skip.contains(&step.node.id))
                    {
                        continue;
                    }
                    let cost = distance[&node].add(&step);
                    if distance.get(&src).is_some_and(|&d| d <= cost) {
                        continue;
                    }
                    if distance.insert(src, cost).is_none() {
                        layer.push(src);
                    }
                    parent.insert(src, (node, step));
                }
            }
            if self.exact && layer.is_empty() {
                self.mismatch = pending.checked_sub(1);
            }
            frontier = layer;
        }
        Ok(None)
    }

    fn alternatives(
        &mut self,
        first: Vec<Step>,
        limit: usize,
        avoid: &HashSet<i64>,
        via: &[i64],
    ) -> Result<Vec<Vec<Step>>> {
        let to = first.last().unwrap().node.id;
        let mut seen = HashSet::from([ids(&first)]);
        let mut routes = vec![first];
        let mut candidates = Vec::new();
        while routes.len() < limit {
            let last = routes.last().unwrap();
            let mut banned = avoid.clone();
            let mut pending = via;
            for i in 0..last.len() - 1 {
                let skip = routes
                    .iter()
                    .filter(|p| {
                        p.len() > i + 1
                            && p[..=i]
                                .iter()
                                .map(|e| e.node.id)
                                .eq(last[..=i].iter().map(|e| e.node.id))
                    })
                    .map(|p| p[i + 1].node.id)
                    .collect();
                if let Some(spur) = self.shortest(last[i], to, &banned, &skip, pending)? {
                    let mut candidate = last[..=i].to_vec();
                    candidate.extend_from_slice(&spur[1..]);
                    if seen.insert(ids(&candidate)) {
                        candidates.push(candidate);
                    }
                }
                if self.remaining == 0 {
                    return Ok(routes);
                }
                pending = &pending[..Visit::at(last[i].node, pending).pending];
                banned.insert(last[i].node.id);
            }
            let Some((index, _)) = candidates
                .iter()
                .enumerate()
                .min_by_key(|(_, p)| p.iter().fold(Cost::default(), Cost::add))
            else {
                break;
            };
            routes.push(candidates.swap_remove(index));
        }
        Ok(routes)
    }
}

fn ids(path: &[Step]) -> Vec<i64> {
    path.iter().map(|e| e.node.id).collect()
}

impl Query<'_> {
    pub fn path(&self, from: i64, to: i64, indirect: bool) -> Result<Option<Vec<Hop>>> {
        Ok(self
            .paths(
                from,
                to,
                PathOptions {
                    indirect,
                    ..Default::default()
                },
            )?
            .map(|mut p| p.routes.pop().unwrap_or_default()))
    }

    pub fn paths(&self, from: i64, to: i64, options: PathOptions) -> Result<Option<Routes>> {
        let PathOptions {
            indirect,
            exact,
            limit,
            avoid,
            mut via,
            access,
        } = options;
        if via.len() > PathOptions::max_via(exact) || (exact && !avoid.is_empty()) {
            return Ok(None);
        }
        for id in std::iter::once(from).chain(via.iter().copied()) {
            if self.kind_of(id)? != Some(Kind::Function) {
                return Ok(None);
            }
        }
        let mut next = HashMap::new();
        let users = match self.kind_of(to)? {
            Some(Kind::Function) if access == Access::Any => Users::new(),
            Some(Kind::Field | Kind::Global) if !exact => {
                let users = self.accessors(to, access)?;
                let mut sources: Vec<_> = users.keys().copied().map(Step::direct).collect();
                sources.sort_unstable_by_key(|step| users[&step.node.id].order);
                next.insert(State::new(to), sources);
                users
            }
            _ => return Ok(None),
        };
        let mut search = Search {
            walk: Walk::new(self, indirect),
            next,
            remaining: usize::MAX,
            users,
            exact,
            mismatch: None,
        };
        let limit = if exact {
            via.insert(0, from);
            via.push(to);
            1
        } else {
            limit.clamp(1, PathOptions::MAX_ROUTES)
        };
        let avoid = avoid.into_iter().collect();
        let mut routes = Vec::new();
        if let Some(first) =
            search.shortest(Step::direct(to), from, &avoid, &HashSet::new(), &via)?
        {
            search.remaining = 500_000;
            for mut chain in search.alternatives(first, limit, &avoid, &via)? {
                chain.reverse();
                let mut path = Vec::with_capacity(chain.len());
                for (i, step) in chain.iter().enumerate() {
                    let Some(sym) = self.sym(step.node.id)? else {
                        return Ok(None);
                    };
                    let next = chain.get(i + 1).map(|e| e.node.id);
                    let site = search.users.get(&sym.id).filter(|_| next == Some(to));
                    let mut hop = if let Some(user) = site {
                        let mut hop = self.hop(sym, *step, None, &[])?;
                        hop.file = Some(user.first.file);
                        hop.line = Some(user.first.line);
                        hop.path = Some(self.file_path(user.first.file)?);
                        hop.access = Some(user.first.roles);
                        hop
                    } else {
                        self.hop(sym, *step, next, &chain[..i])?
                    };
                    search.bindings(&chain, i, &mut hop)?;
                    path.push(hop);
                }
                routes.push(path);
            }
        }
        let mismatch = if let Some(at) = search.mismatch {
            let (Some(caller), Some(callee)) = (self.sym(via[at])?, self.sym(via[at + 1])?) else {
                return Ok(None);
            };
            Some(Mismatch {
                at,
                from: caller.name,
                to: callee.name,
            })
        } else {
            None
        };
        Ok(Some(Routes {
            routes,
            limited: search.remaining == 0,
            mismatch,
        }))
    }
}
