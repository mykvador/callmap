use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{Access, Hop, PathOptions, Query, calls::Walk};
use crate::db::Result;
use crate::model::{EdgeKind, Kind, flag, role};

#[derive(Serialize)]
pub struct Overview {
    root: String,
    name: Option<String>,
    counts: HashMap<Kind, i64>,
    units: i64,
    broken: i64,
    entry: Vec<Ranked>,
    called: Vec<Ranked>,
    types: Vec<Ranked>,
    examples: Vec<Vec<Hop>>,
}

#[derive(Serialize)]
struct Ranked {
    id: i64,
    name: String,
    kind: Kind,
    path: String,
    n: i64,
}

impl Query<'_> {
    pub fn overview(&self) -> Result<Overview> {
        let mut totals = self
            .conn
            .prepare("SELECT kind,count(*) FROM symbols WHERE kind NOT IN (?1,?2) GROUP BY kind")?;
        let counts = totals
            .query_map([Kind::Param as u8, Kind::Local as u8], |r| {
                Ok((Kind::from_u8(r.get(0)?), r.get(1)?))
            })?
            .collect::<Result<_>>()?;
        let (units, broken) = self.conn.query_row(
            "SELECT count(*),count(*) FILTER (WHERE errors>0) FROM units",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let entry = self.ranked(
            "SELECT s.id,s.name,s.kind,f.path,0 FROM symbols s JOIN files f ON f.id=s.file
             WHERE s.kind=?1 AND s.name='main' AND s.flags & ?2 != 0 ORDER BY f.path LIMIT 100",
            params![Kind::Function as u8, flag::DEFINED],
        )?;
        let called = self.ranked(
            "SELECT s.id,s.name,s.kind,f.path,count(*) AS n FROM edges e
             JOIN symbols s ON s.id=e.dst JOIN files f ON f.id=s.file
             WHERE e.kind=?1 AND s.flags & ?2 = 0
             GROUP BY e.dst ORDER BY n DESC,s.name,f.path LIMIT 15",
            params![EdgeKind::Call as u8, flag::EXTERNAL],
        )?;
        let types = self.ranked(
            "SELECT p.id,p.name,p.kind,f.path,count(DISTINCT e.src) AS n FROM edges e
             JOIN symbols s ON s.id=e.dst JOIN symbols p ON p.id=s.parent JOIN files f ON f.id=p.file
             WHERE e.kind=?1 AND s.kind=?2 AND p.kind=?3 AND p.name!='' AND p.flags & ?4=0
             GROUP BY p.id ORDER BY n DESC,p.name,f.path LIMIT 15",
            params![EdgeKind::Use as u8, Kind::Field as u8, Kind::Struct as u8, flag::EXTERNAL],
        )?;
        Ok(Overview {
            root: self.root.display().to_string(),
            name: self
                .root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned()),
            counts,
            units,
            broken,
            entry,
            called,
            types,
            examples: self.examples()?,
        })
    }

    fn ranked(&self, sql: &str, params: impl rusqlite::Params) -> Result<Vec<Ranked>> {
        self.conn
            .prepare(sql)?
            .query_map(params, |r| {
                Ok(Ranked {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    kind: Kind::from_u8(r.get(2)?),
                    path: self.relative(&r.get::<_, String>(3)?),
                    n: r.get(4)?,
                })
            })?
            .collect()
    }

    fn examples(&self) -> Result<Vec<Vec<Hop>>> {
        let root = self
            .conn
            .query_row(
                "SELECT s.id FROM edges e JOIN symbols s ON s.id=e.src
             WHERE e.kind=?1 AND s.kind=?2 AND e.src!=e.dst AND s.file IS NOT NULL
             GROUP BY s.id ORDER BY s.name='main' DESC, s.name='start_kernel' DESC,
             count(*) DESC,s.name,(SELECT path FROM files WHERE id=s.file) LIMIT 1",
                params![EdgeKind::Call as u8, Kind::Function as u8],
                |r| r.get(0),
            )
            .optional()?;
        let Some(root) = root else {
            return Ok(Vec::new());
        };
        let mut walk = Walk::new(self, true);
        let next = self.direct_examples(root)?;
        let mut direct = None;
        let mut write = None;
        let mut callback = None;
        for src in next.iter().copied().chain([root]) {
            if direct.is_none() {
                direct = self
                    .direct_examples(src)?
                    .into_iter()
                    .find(|dst| *dst != root && !next.contains(dst));
            }
            if write.is_none() {
                write = self
                    .conn
                    .query_row(
                        "SELECT e.dst FROM edges e JOIN symbols s ON e.dst=s.id
                     WHERE e.src=?1 AND e.kind=?2 AND s.kind=?3 AND e.roles & ?4 != 0
                       AND s.file IS NOT NULL AND s.name!='' ORDER BY s.name LIMIT 1",
                        params![src, EdgeKind::Use as u8, Kind::Field as u8, role::WRITE],
                        |r| r.get(0),
                    )
                    .optional()?;
            }
            if callback.is_none() {
                for (slot, _, _) in self
                    .edges(src, EdgeKind::CallVia, false)?
                    .into_iter()
                    .take(4)
                {
                    let Some(site) = self.call_sites(src, slot)?.first().copied() else {
                        continue;
                    };
                    if let [dst] = walk.targets(&site)? {
                        if *dst != root && !next.contains(dst) {
                            callback = Some(*dst);
                            break;
                        }
                    }
                }
            }
            if direct.is_some() && write.is_some() && callback.is_some() {
                break;
            }
        }
        let mut examples = Vec::new();
        for (target, access, pointers) in [
            (write, Access::Write, false),
            (direct.or_else(|| next.first().copied()), Access::Any, false),
            (callback, Access::Any, true),
        ] {
            let Some(dst) = target else { continue };
            if let Some(mut routes) = self.paths(
                root,
                dst,
                PathOptions {
                    indirect: pointers,
                    access,
                    ..Default::default()
                },
            )? {
                if let Some(path) = routes.routes.pop() {
                    if !pointers || path.iter().any(|hop| hop.via.is_some()) {
                        examples.push(path);
                    }
                }
            }
        }
        Ok(examples)
    }

    fn direct_examples(&self, src: i64) -> Result<Vec<i64>> {
        self.conn
            .prepare_cached(
                "SELECT s.id FROM edges e JOIN symbols s ON s.id=e.dst
             WHERE e.src=?1 AND e.kind=?2 AND s.file IS NOT NULL AND s.flags & ?3 != 0
               AND e.src!=e.dst ORDER BY s.name,(SELECT path FROM files WHERE id=s.file) LIMIT 8",
            )?
            .query_map(params![src, EdgeKind::Call as u8, flag::DEFINED], |r| {
                r.get(0)
            })?
            .collect()
    }
}
