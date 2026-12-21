use super::{Query, Sym};
use crate::model::Kind;

impl Sym {
    pub fn qualified(&self) -> String {
        match (&self.parent, self.kind) {
            (Some(p), Kind::Field | Kind::Enumerator) => format!("{p}.{}", self.name),
            _ => self.name.clone(),
        }
    }

    pub fn location(&self) -> String {
        match (&self.path, self.line) {
            (Some(path), Some(line)) => format!("{path}:{line}"),
            (Some(path), None) => path.clone(),
            _ => "external".into(),
        }
    }
}

impl Query<'_> {
    pub fn frame_candidates(&self, names: &[&str]) -> crate::db::Result<Vec<Sym>> {
        let mut st = self.conn.prepare_cached(
            "SELECT s.id FROM symbols s LEFT JOIN files f ON f.id=s.file
             WHERE s.kind=?1 AND s.name IN (SELECT value FROM json_each(?2))
             ORDER BY s.name, f.path, s.line, s.id",
        )?;
        let mut rows = st.query(rusqlite::params![
            Kind::Function as u8,
            serde_json::to_string(names).unwrap()
        ])?;
        let mut matches = Vec::new();
        while let Some(row) = rows.next()? {
            if let Some(sym) = self.sym(row.get(0)?)? {
                matches.push(sym);
            }
        }
        Ok(matches)
    }

    pub fn select(&self, selector: &str, kinds: &[Kind]) -> Result<Sym, String> {
        let selector = selector.trim();
        let get = |id| self.sym(id).map_err(|e| e.to_string());
        let allowed = |s: &Sym| kinds.is_empty() || kinds.contains(&s.kind);
        if let Some(id) = selector.strip_prefix('#').and_then(|s| s.parse().ok()) {
            return get(id)?
                .filter(allowed)
                .ok_or_else(|| format!("no matching symbol {selector}"));
        }
        let (qualified, file) = selector
            .split_once('@')
            .map_or((selector, None), |(s, p)| (s, Some(p.replace('\\', "/"))));
        let normalized = qualified.replace("->", ".").replace("::", ".");
        let (parent, name) = normalized
            .rsplit_once('.')
            .map_or((None, normalized.as_str()), |(p, n)| (Some(p), n));
        if name.is_empty() {
            return Err("expected a symbol name".into());
        }
        let mut candidates = Vec::new();
        let mut st = self
            .conn
            .prepare_cached(
                "SELECT s.id FROM symbols s LEFT JOIN symbols p ON p.id=s.parent
             WHERE s.name=?1 AND (?2 IS NULL OR p.name=?2) AND s.kind NOT IN (10,11)
             ORDER BY s.id",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = st
            .query(rusqlite::params![name, parent])
            .map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let Some(s) = get(row.get(0).map_err(|e| e.to_string())?)? else {
                continue;
            };
            if !allowed(&s) || (file.is_some() && s.path != file) {
                continue;
            }
            candidates.push(s);
            if candidates.len() == 11 {
                break;
            }
        }
        match candidates.len() {
            0 => Err(format!(
                "no matching symbol {selector}. Try callmap search {name}"
            )),
            1 => Ok(candidates.pop().unwrap()),
            _ => {
                candidates.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
                let mut message =
                    format!("ambiguous symbol {selector}. Use name@relative/path.c or '#id'");
                for s in candidates.iter().take(10) {
                    message.push_str(&format!(
                        "\n  #{}  {}  {}",
                        s.id,
                        s.qualified(),
                        s.location()
                    ));
                }
                if candidates.len() > 10 {
                    message.push_str("\n  ...");
                }
                Err(message)
            }
        }
    }
}
