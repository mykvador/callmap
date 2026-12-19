use super::access::{Access, Users};
use super::arguments::{State, Step};
use super::{Hop, Query, Walk};
use crate::{db::Result, model::Kind};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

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
    fn shortest(
        &mut self,
        start: Step,
        end: i64,
        avoid: &HashSet<i64>,
        skip: &HashSet<i64>,
    ) -> Result<Option<Vec<Step>>> {
        if avoid.contains(&start.node.id) || avoid.contains(&end) {
            return Ok(None);
        }
        let mut frontier = vec![start.node];
        let mut parent = HashMap::from([(start.node, (start.node, start))]);
        let mut distance = HashMap::from([(start.node, (0, 0))]);
        let mut depth = 0;
        while !frontier.is_empty() {
            if let Some(&found) = frontier
                .iter()
                .filter(|s| s.id == end)
                .min_by_key(|s| distance[s])
            {
                let mut node = found;
                let mut path = Vec::new();
                loop {
                    let (next, step) = parent[&node];
                    path.push(step);
                    if node == start.node {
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
                let edges = match self.next.entry(node) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(self.walk.incoming(node)?)
                    }
                };
                self.remaining = self.remaining.saturating_sub(1 + edges.len());
                for &step in edges.iter() {
                    let src = step.node;
                    if avoid.contains(&src.id) || (node == start.node && skip.contains(&src.id)) {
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
    ) -> Result<Vec<Vec<Step>>> {
        let to = first.last().unwrap().node.id;
        let mut seen = HashSet::from([ids(&first)]);
        let mut routes = vec![first];
        let mut candidates = Vec::new();
        while routes.len() < limit {
            let last = routes.last().unwrap();
            let mut banned = avoid.clone();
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
                if let Some(spur) = self.shortest(last[i], to, &banned, &skip)? {
                    let mut candidate = last[..=i].to_vec();
                    candidate.extend_from_slice(&spur[1..]);
                    if seen.insert(ids(&candidate)) {
                        candidates.push(candidate);
                    }
                }
                if self.remaining == 0 {
                    return Ok(routes);
                }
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
            .paths(from, to, indirect, 1, &[], Access::Any)?
            .map(|mut p| p.routes.pop().unwrap_or_default()))
    }

    pub fn paths(
        &self,
        from: i64,
        to: i64,
        indirect: bool,
        limit: usize,
        avoid: &[i64],
        access: Access,
    ) -> Result<Option<Routes>> {
        if self.kind_of(from)? != Some(Kind::Function) {
            return Ok(None);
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
        let avoid = avoid.iter().copied().collect();
        let mut routes = Vec::new();
        if let Some(first) = search.shortest(Step::direct(to), from, &avoid, &HashSet::new())? {
            search.remaining = 500_000;
            for mut chain in search.alternatives(first, limit.clamp(1, 5), &avoid)? {
                chain.reverse();
                let mut path = Vec::with_capacity(chain.len());
                for (i, step) in chain.iter().enumerate() {
                    let Some(sym) = self.sym(step.node.id)? else {
                        return Ok(None);
                    };
                    let next = chain.get(i + 1).map(|e| e.node.id);
                    let site = search.users.get(&sym.id).filter(|_| next == Some(to));
                    let hop = if let Some(user) = site {
                        let mut hop = self.hop(sym, *step, None, &[])?;
                        hop.file = Some(user.first.file);
                        hop.line = Some(user.first.line);
                        hop.path = Some(self.file_path(user.first.file)?);
                        hop.access = Some(user.first.roles);
                        hop
                    } else {
                        self.hop(sym, *step, next, &chain[..i])?
                    };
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
