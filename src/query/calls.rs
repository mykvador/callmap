use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry};

use rusqlite::OptionalExtension;
use serde::Serialize;

use super::{Query, Sym};
use crate::db::Result;
use crate::model::{EdgeKind, Kind};

#[derive(Serialize)]
pub struct Assignment {
    slot: Sym,
    value: Sym,
    file: i64,
    path: String,
    line: i64,
}

#[derive(Serialize)]
pub struct Hop {
    pub sym: Sym,
    pub via: Option<Sym>,
    pub file: Option<i64>,
    pub line: Option<i64>,
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver: Option<Sym>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Assignment>,
}

#[derive(Clone, Copy)]
pub(super) struct CallSite {
    pub slot: i64,
    pub receiver: Option<i64>,
    pub file: i64,
    pub line: i64,
    pub start: i64,
}

#[derive(Clone, Copy)]
pub(super) struct Link {
    pub id: i64,
    pub via: Option<CallSite>,
}

pub(super) struct Walk<'q, 'c> {
    query: &'q Query<'c>,
    pointers: bool,
    targets: HashMap<(i64, Option<i64>), Vec<i64>>,
}

impl<'q, 'c> Walk<'q, 'c> {
    pub(super) fn new(query: &'q Query<'c>, pointers: bool) -> Self {
        Walk {
            query,
            pointers,
            targets: HashMap::new(),
        }
    }

    pub(super) fn targets(&mut self, site: CallSite) -> Result<&[i64]> {
        let key = (site.slot, site.receiver);
        Ok(match self.targets.entry(key) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(self.query.resolve(site.slot, site.receiver, None)?.0),
        })
    }

    pub(super) fn matching(
        &mut self,
        caller: i64,
        slot: i64,
        target: i64,
    ) -> Result<Vec<CallSite>> {
        let mut matches = Vec::new();
        for site in self.query.call_sites(caller, slot)? {
            if self.targets(site)?.contains(&target) {
                matches.push(site);
            }
        }
        Ok(matches)
    }

    pub(super) fn outgoing(&mut self, id: i64) -> Result<Vec<Link>> {
        let mut out: Vec<_> = self
            .query
            .edges(id, EdgeKind::Call, false)?
            .into_iter()
            .map(|(id, _, _)| Link { id, via: None })
            .collect();
        if self.pointers {
            for (slot, _, _) in self.query.edges(id, EdgeKind::CallVia, false)? {
                for site in self.query.call_sites(id, slot)? {
                    out.extend(self.targets(site)?.iter().map(|&id| Link {
                        id,
                        via: Some(site),
                    }));
                }
            }
        }
        Ok(out)
    }
}

impl Query<'_> {
    pub(super) fn call_sites(&self, caller: i64, slot: i64) -> Result<Vec<CallSite>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT file,line,start,receiver FROM occurrences
             WHERE container=?1 AND symbol=?2 AND role & 4 != 0 ORDER BY file,start,receiver",
        )?;
        stmt.query_map([caller, slot], |r| {
            Ok(CallSite {
                slot,
                file: r.get(0)?,
                line: r.get(1)?,
                start: r.get(2)?,
                receiver: r.get(3)?,
            })
        })?
        .collect()
    }

    fn file_path(&self, file: i64) -> Result<String> {
        self.conn
            .prepare_cached("SELECT path FROM files WHERE id=?1")?
            .query_row([file], |r| Ok(self.relative(&r.get::<_, String>(0)?)))
    }

    fn values(&self, slot: i64, receiver: Option<i64>) -> Result<Vec<i64>> {
        if let Some(record) = receiver {
            return self.conn.prepare_cached(
               "SELECT DISTINCT value FROM assigns WHERE slot=?1 AND container=?2 ORDER BY value")?
              .query_map([slot,record],|r|r.get(0))?.collect();
        }
        Ok(self
            .edges(slot, EdgeKind::Holds, false)?
            .into_iter()
            .map(|e| e.0)
            .collect())
    }

    pub fn targets(&self, slot: i64) -> Result<Vec<i64>> {
        Ok(self.resolve(slot, None, None)?.0)
    }

    // only the first assignment belongs to the receiver. a callback
    // forwarded through another slot has its own assignment sites
    fn resolve(
        &self,
        slot: i64,
        receiver: Option<i64>,
        prove: Option<i64>,
    ) -> Result<(Vec<i64>, Vec<Assignment>)> {
        let mut prev = HashMap::from([(slot, slot)]);
        let mut queue = VecDeque::from([slot]);
        let mut targets = Vec::new();
        while let Some(src) = queue.pop_front() {
            for value in self.values(src, if src == slot { receiver } else { None })? {
                if let Entry::Vacant(e) = prev.entry(value) {
                    e.insert(src);
                    if Some(value) == prove {
                        let mut chain = Vec::new();
                        let mut dest = value;
                        while dest != slot {
                            let source = prev[&dest];
                            let owner = if source == slot { receiver } else { None };
                            let (file,line)=self.conn.prepare_cached(
                                "SELECT file,line FROM assigns WHERE slot=?1 AND value=?2 AND (?3 IS NULL OR container=?3)
                                  ORDER BY file,start LIMIT 1")?
                                .query_row(rusqlite::params![source,dest,owner],|r|Ok((r.get(0)?,r.get(1)?)))?;
                            if let (Some(sym), Some(value)) = (self.sym(source)?, self.sym(dest)?) {
                                chain.push(Assignment {
                                    slot: sym,
                                    value,
                                    file,
                                    line,
                                    path: self.file_path(file)?,
                                });
                            }
                            dest = source;
                        }
                        chain.reverse();
                        return Ok((targets, chain));
                    }
                    match self.kind_of(value)? {
                        Some(Kind::Function) => targets.push(value),
                        Some(k) if k.is_slot() => queue.push_back(value),
                        _ => {}
                    }
                }
            }
        }
        Ok((targets, Vec::new()))
    }

    pub(super) fn holders(&self, func: i64) -> Result<Vec<i64>> {
        let mut seen = HashSet::from([func]);
        let mut queue = VecDeque::from([func]);
        let mut out = Vec::new();
        while let Some(v) = queue.pop_front() {
            for (slot, _, _) in self.edges(v, EdgeKind::Holds, true)? {
                if seen.insert(slot) {
                    out.push(slot);
                    queue.push_back(slot);
                }
            }
        }
        Ok(out)
    }

    fn hop(&self, sym: Sym, next: Option<Link>) -> Result<Hop> {
        let mut hop = Hop {
            file: sym.file,
            line: sym.line,
            path: sym.path.clone(),
            sym,
            via: None,
            receiver: None,
            evidence: Vec::new(),
        };
        if let Some(link) = next {
            let loc = if let Some(site) = link.via {
                hop.via = self.sym(site.slot)?;
                hop.receiver = site.receiver.map(|id| self.sym(id)).transpose()?.flatten();
                hop.evidence = self.resolve(site.slot, site.receiver, Some(link.id))?.1;
                Some((site.file, site.line))
            } else {
                self.conn
                    .prepare_cached(
                        "SELECT file,line FROM occurrences
                  WHERE container=?1 AND symbol=?2 AND role & 4 != 0 ORDER BY file,start LIMIT 1",
                    )?
                    .query_row([hop.sym.id, link.id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?
            };
            if let Some((file, line)) = loc {
                hop.file = Some(file);
                hop.line = Some(line);
                hop.path = Some(self.file_path(file)?);
            }
        }
        Ok(hop)
    }

    pub fn path(&self, from: i64, to: i64, indirect: bool) -> Result<Option<Vec<Hop>>> {
        if self.kind_of(from)? != Some(Kind::Function) || self.kind_of(to)? != Some(Kind::Function)
        {
            return Ok(None);
        }
        let mut walk = Walk::new(self, indirect);
        let mut queue = VecDeque::from([from]);
        let mut prev = HashMap::from([(
            from,
            Link {
                id: from,
                via: None,
            },
        )]);
        while let Some(src) = queue.pop_front() {
            if prev.contains_key(&to) {
                break;
            }
            for link in walk.outgoing(src)? {
                if let Entry::Vacant(e) = prev.entry(link.id) {
                    e.insert(Link {
                        id: src,
                        via: link.via,
                    });
                    queue.push_back(link.id);
                }
            }
        }
        let mut path = Vec::new();
        if prev.contains_key(&to) {
            let mut id = to;
            let mut next = None;
            loop {
                let Some(sym) = self.sym(id)? else {
                    return Ok(None);
                };
                path.push(self.hop(sym, next)?);
                if id == from {
                    break;
                }
                next = Some(Link {
                    id,
                    via: prev[&id].via,
                });
                id = prev[&id].id;
            }
            path.reverse();
        }
        Ok(Some(path))
    }
}
