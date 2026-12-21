use std::collections::{BTreeMap, HashSet};

use rusqlite::params;
use serde::Serialize;

use super::Query;
use crate::db::Result;
use crate::model::{Kind, role};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum Access {
    #[default]
    Any,
    Read,
    ReadOnly,
    Write,
    Update,
    Address,
}

impl Access {
    fn matches(self, roles: u16) -> bool {
        match self {
            Self::Any => roles & (role::CALL | role::READ | role::WRITE | role::ADDR) != 0,
            Self::Read | Self::ReadOnly => roles & role::READ != 0,
            Self::Write => roles & role::WRITE != 0,
            Self::Update => roles & (role::READ | role::WRITE) == (role::READ | role::WRITE),
            Self::Address => roles & role::ADDR != 0,
        }
    }
}

#[derive(Debug, Serialize, Clone, Copy)]
pub struct AccessSite {
    pub file: i64,
    pub line: i64,
    pub roles: u16,
}

#[derive(Debug)]
pub struct User {
    pub order: usize,
    pub roles: u16,
    pub first: AccessSite,
}

pub type Users = BTreeMap<i64, User>;

impl Query<'_> {
    pub(super) fn accessors(&self, target: i64, mode: Access) -> Result<Users> {
        let mut users = Users::new();
        let mut writers = HashSet::new();
        let mut statement = self.conn.prepare_cached(
            "SELECT o.container, o.file, o.line, o.role
             FROM occurrences o JOIN symbols s ON s.id=o.container
             LEFT JOIN files f ON f.id=s.file
             WHERE o.symbol=?1 AND s.kind=?2
             ORDER BY f.path, s.start, s.usr, o.file, o.start",
        )?;
        let mut rows = statement.query(params![target, Kind::Function as u8])?;
        while let Some(row) = rows.next()? {
            let caller: i64 = row.get(0)?;
            let roles: u16 = row.get(3)?;
            if mode == Access::ReadOnly && roles & (role::WRITE | role::ADDR) != 0 {
                writers.insert(caller);
            }
            if !mode.matches(roles) {
                continue;
            }
            let first = AccessSite {
                file: row.get(1)?,
                line: row.get(2)?,
                roles,
            };
            let order = users.len();
            users
                .entry(caller)
                .and_modify(|u| u.roles |= roles)
                .or_insert(User {
                    order,
                    roles,
                    first,
                });
        }
        for caller in writers {
            users.remove(&caller);
        }
        Ok(users)
    }
}
