use serde::Serialize;
use std::path::Path;

use super::Query;
use crate::db::Result;

#[derive(Serialize)]
pub struct Report {
    pub clang: String,
    pub compdb: Option<String>,
    pub units: i64,
    pub broken: i64,
    pub failed: i64,
    pub errors: i64,
    pub matches: usize,
    pub problems: Vec<Problem>,
}

#[derive(Serialize)]
pub struct Problem {
    pub unit: String,
    pub errors: i64,
    pub message: String,
    pub path: String,
    pub file: Option<i64>,
    pub line: Option<i64>,
}

impl Query<'_> {
    pub fn diagnostics(&self, filter: &str, offset: usize, limit: usize) -> Result<Report> {
        let meta = |key: &str| -> Result<String> {
            self.conn.query_row(
                "SELECT coalesce((SELECT value FROM meta WHERE key=?1),'')",
                [key],
                |r| r.get(0),
            )
        };
        let compdb = meta("compdb")?;
        let filter = filter.trim().to_lowercase();
        let (units,broken,failed,errors)=self.conn.query_row(
            "SELECT count(*), count(*) FILTER (WHERE errors>0), coalesce(sum(failed),0), coalesce(sum(errors),0) FROM units",
            [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))
        )?;
        let mut st = self.conn.prepare(
            "SELECT u.file,u.errors,u.problem,f.id,coalesce(u.problem_file,u.file),u.problem_line
             FROM units u LEFT JOIN files f ON f.path=coalesce(u.problem_file,u.file)
             WHERE u.errors>0 ORDER BY u.failed DESC,u.problem,u.file",
        )?;
        let mut problems = Vec::new();
        let mut matches = 0;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let unit = self.relative(&r.get::<_, String>(0)?);
            let message: String = r.get(2)?;
            let location: String = r.get(4)?;
            let path = self.relative(&location);
            if !filter.is_empty()
                && ![&unit, &path, &message]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&filter))
            {
                continue;
            }
            matches += 1;
            if matches <= offset || problems.len() >= limit {
                continue;
            }
            problems.push(Problem {
                unit,
                errors: r.get(1)?,
                message,
                path,
                file: if Path::new(&location).starts_with(self.root) {
                    r.get(3)?
                } else {
                    None
                },
                line: r.get(5)?,
            });
        }
        Ok(Report {
            clang: meta("clang")?,
            compdb: (!compdb.is_empty()).then(|| self.relative(&compdb)),
            units,
            broken,
            failed,
            errors,
            matches,
            problems,
        })
    }
}
