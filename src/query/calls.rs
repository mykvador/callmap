use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry};

use serde::Serialize;

use super::{Query, Sym};

mod access;
mod arguments;
use arguments::Step;
mod impact;
mod paths;

use crate::db::Result;
use crate::model::{EdgeKind, Kind, role};
pub use access::Access;
pub use impact::Impact;
pub use paths::{PathOptions, Routes};

#[derive(Serialize)]
pub struct Assignment {
    pub slot: Sym,
    pub value: Sym,
    pub file: i64,
    pub path: String,
    pub line: i64,
}

#[derive(Serialize)]
pub struct Binding {
    pub at: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<Sym>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<u32>,
    pub file: i64,
    pub line: i64,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver: Option<Sym>,
    pub evidence: Vec<Assignment>,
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<Binding>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub more_bindings: bool,
}

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
struct Table {
    symbol: i64,
    element: Option<u32>,
}

#[derive(Clone, Copy)]
pub(super) struct CallSite {
    pub slot: i64,
    conditional: bool,
    table: Option<Table>,
    bound: Option<i64>,
    parameter: Option<i64>,
    pub file: i64,
    pub line: i64,
    pub start: i64,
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

    pub(super) fn targets<'s>(&'s mut self, site: &'s CallSite) -> Result<&'s [i64]> {
        if let Some(target) = &site.bound {
            return Ok(std::slice::from_ref(target));
        }
        self.targets_for(site.slot, site.table)
    }

    fn targets_for(&mut self, slot: i64, table: Option<Table>) -> Result<&[i64]> {
        let key = (slot, table);
        Ok(match self.targets.entry(key) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(self.query.resolve(slot, table, None)?.0),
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
            if self.targets(&site)?.contains(&target) {
                matches.push(site);
            }
        }
        Ok(matches)
    }
}

impl Query<'_> {
    pub(super) fn call_sites(&self, caller: i64, slot: i64) -> Result<Vec<CallSite>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT o.file,o.line,o.start,o.receiver,o.element,r.kind,o.role FROM occurrences o
             LEFT JOIN symbols r ON r.id=o.receiver
             WHERE o.container=?1 AND o.symbol=?2 AND o.role & 4 != 0
             ORDER BY o.file,o.start,o.receiver,o.element",
        )?;
        stmt.query_map([caller, slot], |r| {
            let element = r.get(4)?;
            let kind = r.get::<_, Option<u8>>(5)?.map(Kind::from_u8);
            let receiver = r.get::<_, Option<i64>>(3)?;
            Ok(CallSite {
                slot,
                conditional: r.get::<_, u16>(6)? & role::CONDITIONAL != 0,
                file: r.get(0)?,
                line: r.get(1)?,
                start: r.get(2)?,
                bound: receiver.filter(|_| kind == Some(Kind::Function)),
                parameter: receiver.filter(|_| kind == Some(Kind::Param)),
                table: receiver
                    .filter(|_| !matches!(kind, Some(Kind::Function | Kind::Param)))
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

    fn hop(&self, sym: Sym, step: Step, next: Option<i64>, callers: &[Step]) -> Result<Hop> {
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
            bindings: Vec::new(),
            more_bindings: false,
        };
        if let Some(target) = next {
            let loc = if let Some(site) = step.via {
                hop.via = self.sym(site.slot)?;
                if let Some(param) = site.parameter {
                    self.explain_receiver(param, site.slot, target, callers, &mut hop)?;
                } else {
                    if let Some(table) = site.table {
                        hop.receiver = self.sym(table.symbol)?;
                        hop.element = table.element;
                    }
                    hop.evidence = self.explain_call(site, target, callers)?;
                }
                Some((site.file, site.line))
            } else {
                step.call_location(self, target)?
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
