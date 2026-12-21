use super::{Assignment, CallSite, Hop, Query, Table, Walk};
use crate::db::Result;
use crate::model::{EdgeKind, Kind, role};
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Required {
    field: Option<i64>,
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

#[derive(Clone, Copy, PartialEq, Eq)]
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
    pub direct_sites: u32,
    pub has_conditional: bool,
    argument: Option<Argument>,
}

impl Step {
    pub fn direct(id: i64) -> Self {
        Self {
            node: State::new(id),
            via: None,
            direct_sites: 0,
            has_conditional: false,
            argument: None,
        }
    }

    pub fn passes_argument(self) -> bool {
        self.argument.is_some()
    }

    pub fn other_binding(self, candidate: Self) -> bool {
        let (Some(a), Some(b)) = (self.argument, candidate.argument) else {
            return false;
        };
        self.node == candidate.node
            && a != b
            && a.slot == b.slot
            && a.container == self.node.id
            && b.container == self.node.id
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
        for (caller, roles, count) in self.query.edges(state.id, EdgeKind::Call, true)? {
            let start = out.len();
            match state.required {
                Some(
                    need @ Required {
                        field: Some(field), ..
                    },
                ) => self.pass_receiver(caller, need, field, &mut out)?,
                Some(need) => self.pass(caller, state.id, need, &mut out)?,
                None => out.push(Step {
                    direct_sites: count as u32,
                    ..Step::direct(caller)
                }),
            }
            if roles & role::CONDITIONAL != 0 {
                for step in &mut out[start..] {
                    step.has_conditional = true;
                }
            }
        }
        if self.pointers {
            for slot in self.query.holders(state.id)? {
                for (caller, _, _) in self.query.edges(slot, EdgeKind::CallVia, true)? {
                    let mut seen = HashSet::new();
                    for site in self.matching(caller, slot, state.id)? {
                        let mut node = State::new(caller);
                        if let Some(param) = site.parameter {
                            node.required = Some(Required {
                                slot: param,
                                target: state.id,
                                field: Some(slot),
                            });
                        } else if site.bound.is_none() {
                            node.required =
                                self.query.parameter(slot, caller)?.map(|param| Required {
                                    slot: param,
                                    target: state.id,
                                    field: None,
                                });
                        }
                        if seen.insert(node) {
                            out.push(Step {
                                node,
                                via: Some(site),
                                direct_sites: 0,
                                has_conditional: site.conditional,
                                argument: None,
                            });
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn pass_receiver(
        &mut self,
        caller: i64,
        need: Required,
        field: i64,
        out: &mut Vec<Step>,
    ) -> Result<()> {
        let mut stmt = self.query.conn.prepare_cached(
            "SELECT value,file,line,start FROM receiver_args
             WHERE slot=?1 AND container=?2 ORDER BY file,start",
        )?;
        let mut rows = stmt.query([need.slot, caller])?;
        let mut known = false;
        while let Some(row) = rows.next()? {
            known = true;
            let Some(value) = row.get::<_, Option<i64>>(0)? else {
                out.push(Step::direct(caller));
                continue;
            };
            let mut node = State::new(caller);
            if self.query.kind_of(value)? == Some(Kind::Param) {
                node.required = Some(Required {
                    slot: value,
                    ..need
                });
            } else {
                let table = Table {
                    symbol: value,
                    element: None,
                };
                let targets = self.targets_for(field, Some(table))?;
                if targets.is_empty() {
                    out.push(Step::direct(caller));
                    continue;
                }
                if !targets.contains(&need.target) {
                    continue;
                }
            }
            out.push(Step {
                node,
                via: None,
                direct_sites: 0,
                has_conditional: false,
                argument: Some(Argument {
                    slot: need.slot,
                    value,
                    file: row.get(1)?,
                    line: row.get(2)?,
                    start: row.get(3)?,
                    container: caller,
                }),
            });
        }
        if !known {
            out.push(Step::direct(caller));
        }
        Ok(())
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
                    node.required = Some(Required { slot, ..need });
                }
            }
            out.push(Step {
                node,
                via: None,
                direct_sites: 0,
                has_conditional: false,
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

    pub(super) fn explain_receiver(
        &self,
        mut slot: i64,
        field: i64,
        target: i64,
        callers: &[Step],
        hop: &mut Hop,
    ) -> Result<()> {
        let mut table = None;
        for step in callers.iter().rev() {
            let Some(arg) = step.argument.filter(|arg| arg.slot == slot) else {
                break;
            };
            let (Some(param), Some(value)) = (self.sym(slot)?, self.sym(arg.value)?) else {
                break;
            };
            slot = arg.value;
            if value.kind != Kind::Param {
                table = Some(Table {
                    symbol: slot,
                    element: None,
                });
                hop.receiver = Some(value.clone());
            }
            hop.evidence.push(Assignment {
                slot: param,
                value,
                file: arg.file,
                line: arg.line,
                path: self.file_path(arg.file)?,
            });
            if table.is_some() {
                break;
            }
        }
        hop.evidence
            .extend(self.resolve(field, table, Some(target))?.1);
        Ok(())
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
