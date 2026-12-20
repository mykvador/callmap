use super::{Assignment, CallSite, Query, Walk};
use crate::db::Result;
use crate::model::{EdgeKind, Kind};
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Required {
    slot: i64,
    target: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct State {
    pub id: i64,
    required: Option<Required>,
}

impl State {
    pub fn new(id: i64) -> Self {
        Self { id, required: None }
    }
}

#[derive(Clone, Copy)]
struct Argument {
    slot: i64,
    value: i64,
    file: i64,
    line: i64,
    start: i64,
    container: i64,
}

#[derive(Clone, Copy)]
pub(super) struct Step {
    pub node: State,
    pub via: Option<CallSite>,
    argument: Option<Argument>,
}

impl Step {
    pub fn direct(id: i64) -> Self {
        Self {
            node: State::new(id),
            via: None,
            argument: None,
        }
    }

    pub fn call_location(self, q: &Query, dst: i64) -> Result<Option<(i64, i64)>> {
        if let Some(arg) = self.argument.filter(|a| a.container == self.node.id) {
            let site = q
                .conn
                .prepare_cached(
                    "SELECT file,line FROM occurrences
                     WHERE container=?1 AND symbol=?2 AND role & 4 != 0 AND file=?3 AND start<=?4
                     ORDER BY start DESC LIMIT 1",
                )?
                .query_row(params![self.node.id, dst, arg.file, arg.start], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            if site.is_some() {
                return Ok(site);
            }
        }
        q.conn
            .prepare_cached(
                "SELECT file,line FROM occurrences
             WHERE container=?1 AND symbol=?2 AND role & 4 != 0 ORDER BY file,start LIMIT 1",
            )?
            .query_row([self.node.id, dst], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
    }
}

impl Walk<'_, '_> {
    pub(super) fn incoming(&mut self, state: State) -> Result<Vec<Step>> {
        let mut out = Vec::new();
        for (caller, _, _) in self.query.edges(state.id, EdgeKind::Call, true)? {
            match state.required {
                Some(need) => self.pass(caller, state.id, need, &mut out)?,
                None => out.push(Step::direct(caller)),
            }
        }
        if self.pointers {
            for slot in self.query.holders(state.id)? {
                for (caller, _, _) in self.query.edges(slot, EdgeKind::CallVia, true)? {
                    let sites = self.matching(caller, slot, state.id)?;
                    let Some(site) = sites
                        .iter()
                        .find(|s| s.bound.is_some())
                        .or(sites.first())
                        .copied()
                    else {
                        continue;
                    };
                    let mut node = State::new(caller);
                    if let Some(param) = self
                        .query
                        .parameter(slot, caller)?
                        .filter(|_| site.bound.is_none())
                    {
                        node.required = Some(Required {
                            slot: param,
                            target: state.id,
                        });
                    }
                    out.push(Step {
                        node,
                        via: Some(site),
                        argument: None,
                    });
                }
            }
        }
        Ok(out)
    }

    fn pass(
        &mut self,
        caller: i64,
        callee: i64,
        need: Required,
        out: &mut Vec<Step>,
    ) -> Result<()> {
        let mut stmt = self.query.conn.prepare_cached(
            "SELECT a.value, a.file, a.line, a.start, a.container, v.kind
             FROM assigns a JOIN symbols v ON v.id=a.value
             WHERE a.slot=?1 AND a.container IN (?2,?3)
             ORDER BY a.file,a.start",
        )?;
        let mut rows = stmt.query(params![need.slot, caller, callee])?;
        while let Some(row) = rows.next()? {
            let value = row.get(0)?;
            let kind = Kind::from_u8(row.get(5)?);
            let mut node = State::new(caller);
            if value != need.target {
                if !kind.is_slot() || !self.targets_for(value, None)?.contains(&need.target) {
                    continue;
                }
                if let Some(slot) = self.query.parameter(value, caller)? {
                    node.required = Some(Required {
                        slot,
                        target: need.target,
                    });
                }
            }
            out.push(Step {
                node,
                via: None,
                argument: Some(Argument {
                    slot: need.slot,
                    value,
                    file: row.get(1)?,
                    line: row.get(2)?,
                    start: row.get(3)?,
                    container: row.get(4)?,
                }),
            });
        }
        Ok(())
    }
}

impl Query<'_> {
    fn parameter(&self, mut slot: i64, owner: i64) -> Result<Option<i64>> {
        let mut seen = HashSet::new();
        loop {
            let (kind, parent) = self
                .conn
                .prepare_cached("SELECT kind,parent FROM symbols WHERE id=?1")?
                .query_row([slot], |r| {
                    Ok((Kind::from_u8(r.get(0)?), r.get::<_, Option<i64>>(1)?))
                })?;
            match kind {
                Kind::Param if parent == Some(owner) => return Ok(Some(slot)),
                Kind::Local if seen.insert(slot) => {
                    let values = self.values(slot, None)?;
                    let [value] = values.as_slice() else {
                        return Ok(None);
                    };
                    slot = *value;
                }
                _ => return Ok(None),
            }
        }
    }

    pub(super) fn explain_call(
        &self,
        site: CallSite,
        target: i64,
        callers: &[Step],
    ) -> Result<Vec<Assignment>> {
        if site.bound == Some(target) {
            let mut stmt = self.conn.prepare_cached(
                "SELECT file,line FROM assigns WHERE slot=?1 AND value=?2 AND file=?3 AND start<?4
                 ORDER BY start DESC LIMIT 1",
            )?;
            let at = stmt
                .query_row(params![site.slot, target, site.file, site.start], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            if let (Some((file, line)), Some(slot), Some(value)) =
                (at, self.sym(site.slot)?, self.sym(target)?)
            {
                return Ok(vec![Assignment {
                    slot,
                    value,
                    file,
                    line,
                    path: self.file_path(file)?,
                }]);
            }
        }
        let mut evidence = Vec::new();
        let mut slot = site.slot;
        for caller in callers.iter().rev() {
            let Some(arg) = caller.argument else { break };
            if arg.slot != slot {
                let (_, chain) = self.resolve(slot, None, Some(arg.slot))?;
                if chain.is_empty() {
                    break;
                }
                evidence.extend(chain);
            }
            if let (Some(sym), Some(value)) = (self.sym(arg.slot)?, self.sym(arg.value)?) {
                evidence.push(Assignment {
                    slot: sym,
                    value,
                    file: arg.file,
                    line: arg.line,
                    path: self.file_path(arg.file)?,
                });
            }
            slot = arg.value;
            if slot == target {
                break;
            }
        }
        if slot != target {
            let table = site.table.filter(|_| slot == site.slot);
            evidence.extend(self.resolve(slot, table, Some(target))?.1);
        }
        Ok(evidence)
    }
}
