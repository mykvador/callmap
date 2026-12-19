use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry};

use rusqlite::OptionalExtension;
use serde::Serialize;

use super::{Query, Sym};

mod access;
mod impact;
mod paths;

use crate::db::Result;
use crate::model::{EdgeKind, Kind};
pub use access::Access;
pub use impact::Impact;
pub use paths::Routes;

#[derive(Serialize)]
pub struct Assignment {
    pub slot: Sym,
    pub value: Sym,
    pub file: i64,
    pub path: String,
    pub line: i64,
}

#[derive(Serialize)]
pub struct Hop {
    pub sym: Sym,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<u16>,
    pub via: Option<Sym>,
    pub file: Option<i64>,
    pub line: Option<i64>,
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver: Option<Sym>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Assignment>,
}

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
struct Table {
    symbol: i64,
    element: Option<u32>,
}

#[derive(Clone, Copy)]
pub(super) struct CallSite {
    pub slot: i64,
    table: Option<Table>,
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
    targets: HashMap<(i64, Option<Table>), Vec<i64>>,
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
        let key = (site.slot, site.table);
        Ok(match self.targets.entry(key) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(self.query.resolve(site.slot, site.table, None)?.0),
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

    fn incoming(&mut self, target: i64) -> Result<Vec<Link>> {
        let mut out: Vec<_> = self
            .query
            .edges(target, EdgeKind::Call, true)?
            .into_iter()
            .map(|(id, _, _)| Link { id, via: None })
            .collect();
        if self.pointers {
            for slot in self.query.holders(target)? {
                for (id, _, _) in self.query.edges(slot, EdgeKind::CallVia, true)? {
                    if let Some(site) = self.matching(id, slot, target)?.into_iter().next() {
                        out.push(Link {
                            id,
                            via: Some(site),
                        });
                    }
                }
            }
        }
        Ok(out)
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
            "SELECT DISTINCT file,line,start,receiver,element FROM occurrences
             WHERE container=?1 AND symbol=?2 AND role & 4 != 0 ORDER BY file,start,receiver,element",
        )?;
        stmt.query_map([caller, slot], |r| {
            let element = r.get(4)?;
            Ok(CallSite {
                slot,
                file: r.get(0)?,
                line: r.get(1)?,
                start: r.get(2)?,
                table: r
                    .get::<_, Option<i64>>(3)?
                    .map(|symbol| Table { symbol, element }),
            })
        })?
        .collect()
    }

    fn file_path(&self, file: i64) -> Result<String> {
        self.conn
            .prepare_cached("SELECT path FROM files WHERE id=?1")?
            .query_row([file], |r| Ok(self.relative(&r.get::<_, String>(0)?)))
    }

    fn values(&self, slot: i64, table: Option<Table>) -> Result<Vec<i64>> {
        if let Some(t) = table {
            return self
                .conn
                .prepare_cached(
                    "SELECT DISTINCT value FROM assigns WHERE slot=?1 AND container=?2
                     AND (?3 IS NULL OR element IS NULL OR element=?3) ORDER BY value",
                )?
                .query_map(rusqlite::params![slot, t.symbol, t.element], |r| r.get(0))?
                .collect();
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

    fn resolve(
        &self,
        slot: i64,
        table: Option<Table>,
        prove: Option<i64>,
    ) -> Result<(Vec<i64>, Vec<Assignment>)> {
        let mut prev = HashMap::from([(slot, slot)]);
        let mut queue = VecDeque::from([slot]);
        let mut targets = Vec::new();
        while let Some(src) = queue.pop_front() {
            for value in self.values(src, table.filter(|_| src == slot))? {
                let Entry::Vacant(e) = prev.entry(value) else {
                    continue;
                };
                e.insert(src);
                if Some(value) == prove {
                    return Ok((targets, self.evidence(&prev, slot, table, value)?));
                }
                match self.kind_of(value)? {
                    Some(Kind::Function) => targets.push(value),
                    Some(k) if k.is_slot() => queue.push_back(value),
                    _ => {}
                }
            }
        }
        Ok((targets, Vec::new()))
    }

    fn evidence(
        &self,
        prev: &HashMap<i64, i64>,
        slot: i64,
        table: Option<Table>,
        mut dest: i64,
    ) -> Result<Vec<Assignment>> {
        let mut site = self.conn.prepare_cached(
            "SELECT file,line FROM assigns WHERE slot=?1 AND value=?2
             AND (?3 IS NULL OR container=?3)
             AND (?4 IS NULL OR element IS NULL OR element=?4)
             ORDER BY file,start LIMIT 1",
        )?;
        let mut chain = Vec::new();
        while dest != slot {
            let source = prev[&dest];
            let owner = table.filter(|_| source == slot);
            let (file, line) = site.query_row(
                rusqlite::params![
                    source,
                    dest,
                    owner.map(|t| t.symbol),
                    owner.and_then(|t| t.element)
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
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
        Ok(chain)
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
            access: None,
            via: None,
            receiver: None,
            element: None,
            evidence: Vec::new(),
        };
        if let Some(link) = next {
            let loc = if let Some(site) = link.via {
                hop.via = self.sym(site.slot)?;
                if let Some(table) = site.table {
                    hop.receiver = self.sym(table.symbol)?;
                    hop.element = table.element;
                }
                hop.evidence = self.resolve(site.slot, site.table, Some(link.id))?.1;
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
}
