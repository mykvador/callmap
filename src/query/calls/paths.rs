use super::access::{Access, Users};
use super::{Hop, Link, Query, Walk};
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
    next: HashMap<i64, Vec<Link>>,
    remaining: usize,
    users: Users,
}

impl Search<'_, '_> {
    fn shortest(
        &mut self,
        from: i64,
        to: i64,
        avoid: &HashSet<i64>,
        skip: &HashSet<i64>,
    ) -> Result<Option<Vec<Link>>> {
        if avoid.contains(&from) || avoid.contains(&to) {
            return Ok(None);
        }
        let mut frontier = vec![from];
        let mut parent = HashMap::from([(
            from,
            Link {
                id: from,
                via: None,
            },
        )]);
        let mut distance = HashMap::from([(from, (0, 0))]);
        let mut depth = 0;
        while !frontier.is_empty() && !parent.contains_key(&to) {
            let mut layer = Vec::new();
            depth += 1;
            for src in frontier {
                if self.remaining == 0 {
                    return Ok(None);
                }
                let edges = match self.next.entry(src) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let mut links = self.walk.outgoing(src)?;
                        if self.users.contains_key(&src) {
                            links.push(Link { id: to, via: None });
                        }
                        e.insert(links)
                    }
                };
                self.remaining = self.remaining.saturating_sub(1 + edges.len());
                for edge in edges.iter() {
                    let dst = edge.id;
                    if avoid.contains(&dst) || (src == from && skip.contains(&dst)) {
                        continue;
                    }
                    let cost = (depth, distance[&src].1 + usize::from(edge.via.is_some()));
                    if distance.get(&dst).is_some_and(|&d| d <= cost) {
                        continue;
                    }
                    if distance.insert(dst, cost).is_none() {
                        layer.push(dst);
                    }
                    parent.insert(
                        dst,
                        Link {
                            id: src,
                            via: edge.via,
                        },
                    );
                }
            }
            frontier = layer;
        }
        if !parent.contains_key(&to) {
            return Ok(None);
        }
        let mut path = Vec::new();
        let mut id = to;
        loop {
            let edge = parent[&id];
            path.push(Link { id, via: edge.via });
            if id == from {
                break;
            }
            id = edge.id;
        }
        path.reverse();
        Ok(Some(path))
    }

    fn alternatives(
        &mut self,
        first: Vec<Link>,
        limit: usize,
        avoid: &HashSet<i64>,
    ) -> Result<Vec<Vec<Link>>> {
        let to = first.last().unwrap().id;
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
                                .map(|e| e.id)
                                .eq(last[..=i].iter().map(|e| e.id))
                    })
                    .map(|p| p[i + 1].id)
                    .collect();
                if let Some(spur) = self.shortest(last[i].id, to, &banned, &skip)? {
                    let mut candidate = last[..=i].to_vec();
                    candidate.extend_from_slice(&spur[1..]);
                    if seen.insert(ids(&candidate)) {
                        candidates.push(candidate);
                    }
                }
                if self.remaining == 0 {
                    return Ok(routes);
                }
                banned.insert(last[i].id);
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

fn ids(path: &[Link]) -> Vec<i64> {
    path.iter().map(|e| e.id).collect()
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
        let users = match self.kind_of(to)? {
            Some(Kind::Function) if access == Access::Any => Users::new(),
            Some(Kind::Field | Kind::Global) => self.accessors(to, access)?,
            _ => return Ok(None),
        };
        let mut search = Search {
            walk: Walk::new(self, indirect),
            next: HashMap::new(),
            remaining: usize::MAX,
            users,
        };
        let avoid = avoid.iter().copied().collect();
        let mut routes = Vec::new();
        if let Some(first) = search.shortest(from, to, &avoid, &HashSet::new())? {
            search.remaining = 500_000;
            for chain in search.alternatives(first, limit.clamp(1, 5), &avoid)? {
                let mut path = Vec::with_capacity(chain.len());
                for (i, step) in chain.iter().enumerate() {
                    let Some(sym) = self.sym(step.id)? else {
                        return Ok(None);
                    };
                    let next = chain.get(i + 1).copied();
                    let site = search
                        .users
                        .get(&sym.id)
                        .filter(|_| next.is_some_and(|n| n.id == to));
                    let hop = if let Some(user) = site {
                        let mut hop = self.hop(sym, None)?;
                        hop.file = Some(user.first.file);
                        hop.line = Some(user.first.line);
                        hop.path = Some(self.file_path(user.first.file)?);
                        hop.access = Some(user.first.roles);
                        hop
                    } else {
                        self.hop(sym, next)?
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
