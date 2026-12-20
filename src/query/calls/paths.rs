use super::access::{Access, Users};
use super::arguments::{State, Step};
use super::{Binding, Hop, Query, Walk};
use crate::{db::Result, model::Kind};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct PathOptions {
    pub indirect: bool,
    pub limit: usize,
    pub avoid: Vec<i64>,
    pub via: Vec<i64>,
    pub access: Access,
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
}

struct Search<'q, 'c> {
    walk: Walk<'q, 'c>,
    next: HashMap<State, Vec<Step>>,
    remaining: usize,
    users: Users,
}

impl Search<'_, '_> {
    fn bindings(&self, chain: &[Step], i: usize, hop: &mut Hop) -> Result<()> {
        if i == 0
            || i + 1 >= chain.len()
            || chain[i].via.is_none()
            || !chain[i - 1].passes_argument()
        {
            return Ok(());
        }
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
        let mut distance = HashMap::from([(origin, (0, 0))]);
        let mut depth = 0;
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
            depth += 1;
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
                    if avoid.contains(&step.node.id)
                        || (node == origin && skip.contains(&step.node.id))
                    {
                        continue;
                    }
                    let cost = (depth, distance[&node].1 + usize::from(step.via.is_some()));
                    if distance.get(&src).is_some_and(|&d| d <= cost) {
                        continue;
                    }
                    if distance.insert(src, cost).is_none() {
                        layer.push(src);
                    }
                    parent.insert(src, (node, step));
                }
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
                .min_by_key(|(_, p)| (p.len(), p.iter().filter(|e| e.via.is_some()).count()))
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
            limit,
            avoid,
            via,
            access,
        } = options;
        if via.len() > 8 {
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
            Some(Kind::Field | Kind::Global) => {
                let users = self.accessors(to, access)?;
                let sources = users.keys().copied().map(Step::direct).collect();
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
        };
        let avoid = avoid.into_iter().collect();
        let mut routes = Vec::new();
        if let Some(first) =
            search.shortest(Step::direct(to), from, &avoid, &HashSet::new(), &via)?
        {
            search.remaining = 500_000;
            for mut chain in search.alternatives(first, limit.clamp(1, 5), &avoid, &via)? {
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
        Ok(Some(Routes {
            routes,
            limited: search.remaining == 0,
        }))
    }
}
