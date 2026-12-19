use std::collections::HashMap;

use rusqlite::{CachedStatement, Connection, params};

use super::Result;

#[derive(Eq, Hash, PartialEq)]
pub(super) struct Site {
    pub file: i64,
    pub start: u32,
    pub len: u32,
    pub line: u32,
    pub symbol: i64,
    pub role: u16,
    pub container: Option<i64>,
    pub receiver: Option<i64>,
    pub element: Option<u32>,
}

pub(super) struct Occurrences<'a> {
    unit: i64,
    prior: HashMap<Site, Vec<i64>>,
    insert: CachedStatement<'a>,
}

impl<'a> Occurrences<'a> {
    pub fn load(conn: &'a Connection, unit: i64) -> Result<Self> {
        let mut select = conn.prepare_cached(
            "SELECT rowid,file,start,len,line,symbol,role,container,receiver,element
             FROM occurrences WHERE unit=?1",
        )?;
        let mut rows = select.query([unit])?;
        let mut prior = HashMap::<Site, Vec<i64>>::new();
        while let Some(row) = rows.next()? {
            let site = Site {
                file: row.get(1)?,
                start: row.get(2)?,
                len: row.get(3)?,
                line: row.get(4)?,
                symbol: row.get(5)?,
                role: row.get(6)?,
                container: row.get(7)?,
                receiver: row.get(8)?,
                element: row.get(9)?,
            };
            prior.entry(site).or_default().push(row.get(0)?);
        }
        let insert = conn.prepare_cached(
            "INSERT INTO occurrences (unit,file,start,len,line,symbol,role,container,receiver,element)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        )?;
        Ok(Self {
            unit,
            prior,
            insert,
        })
    }

    pub fn record(&mut self, site: Site) -> Result<()> {
        if self.prior.get_mut(&site).and_then(Vec::pop).is_some() {
            return Ok(());
        }
        self.insert.execute(params![
            self.unit,
            site.file,
            site.start,
            site.len,
            site.line,
            site.symbol,
            site.role,
            site.container,
            site.receiver,
            site.element,
        ])?;
        Ok(())
    }

    pub fn finish(self, conn: &Connection) -> Result<()> {
        let mut remove = conn.prepare_cached("DELETE FROM occurrences WHERE rowid=?1")?;
        for rowid in self.prior.into_values().flatten() {
            remove.execute([rowid])?;
        }
        Ok(())
    }
}
