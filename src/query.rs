use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};

use std::path::Path;

mod calls;
mod diagnostics;
mod overview;
mod selector;

pub use calls::{Access, Assignment, Hop, Impact, PathOptions, Routes};
pub use diagnostics::Report;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::db::Result;
use crate::model::{EdgeKind, Kind, flag, role};

const MAX_TARGETS: usize = 40;
const MAX_ITEMS: usize = 400;

#[derive(Serialize, Clone)]
pub struct Sym {
    pub id: i64,
    pub name: String,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub ty: String,
    #[serde(rename = "static", skip_serializing_if = "std::ops::Not::not")]
    pub is_static: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub external: bool,
}

#[derive(Serialize)]
pub struct Item {
    pub sym: Sym,
    pub n: i64,
    pub roles: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<Sym>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Item>,
    #[serde(skip_serializing_if = "is_zero")]
    pub more: usize,
}

#[derive(Serialize)]
pub struct Group {
    pub key: &'static str,
    pub title: &'static str,
    pub items: Vec<Item>,
    #[serde(skip_serializing_if = "is_zero")]
    pub more: usize,
}

impl Group {
    fn new(key: &'static str, title: &'static str, mut items: Vec<Item>) -> Group {
        let more = items.len().saturating_sub(MAX_ITEMS);
        items.truncate(MAX_ITEMS);
        Group {
            key,
            title,
            items,
            more,
        }
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Serialize)]
pub struct Neighborhood {
    pub symbol: Sym,
    pub members: Vec<Item>,
    pub incoming: Vec<Group>,
    pub outgoing: Vec<Group>,
}

#[derive(Serialize)]
pub struct Site {
    pub roles: u16,
    pub file: i64,
    pub path: String,
    pub line: i64,
    pub start: i64,
    pub len: i64,
    pub text: String,
}

pub struct Query<'a> {
    conn: &'a Connection,
    root: &'a Path,
}

impl<'a> Query<'a> {
    pub fn new(conn: &'a Connection, root: &'a Path) -> Query<'a> {
        Query { conn, root }
    }

    fn relative(&self, path: &str) -> String {
        relative(self.root, path)
    }

    pub fn sym(&self, id: i64) -> Result<Option<Sym>> {
        self.conn
            .prepare_cached(
                "SELECT s.id, s.name, s.kind, p.name, s.file, f.path, s.line, s.type, s.flags
                 FROM symbols s
                 LEFT JOIN symbols p ON p.id = s.parent
                 LEFT JOIN files f ON f.id = s.file
                 WHERE s.id = ?1",
            )?
            .query_row([id], |r| {
                let flags: u8 = r.get(8)?;
                let path: Option<String> = r.get(5)?;
                Ok(Sym {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    kind: Kind::from_u8(r.get(2)?),
                    parent: r.get(3)?,
                    file: r.get(4)?,
                    path: path.map(|p| self.relative(&p)),
                    line: r.get(6)?,
                    ty: r.get(7)?,
                    is_static: flags & flag::STATIC != 0,
                    external: flags & flag::EXTERNAL != 0,
                })
            })
            .optional()
    }

    fn syms(&self, ids: impl IntoIterator<Item = i64>) -> Result<HashMap<i64, Sym>> {
        let mut out = HashMap::new();
        for id in ids {
            if out.contains_key(&id) {
                continue;
            }
            if let Some(s) = self.sym(id)? {
                out.insert(id, s);
            }
        }
        Ok(out)
    }

    fn edges(&self, id: i64, kind: EdgeKind, incoming: bool) -> Result<Vec<(i64, u16, i64)>> {
        let sql = match (kind, incoming) {
            (EdgeKind::Call | EdgeKind::CallVia | EdgeKind::Holds, true) => {
                "SELECT e.src, e.roles, e.n FROM edges e JOIN symbols s ON s.id=e.src
                 LEFT JOIN files f ON f.id=s.file
                 WHERE e.dst=?1 AND e.kind=?2 ORDER BY f.path, s.start, s.usr"
            }
            (EdgeKind::Holds, false) => {
                "SELECT e.dst, e.roles, e.n FROM edges e JOIN symbols s ON s.id=e.dst
                 LEFT JOIN files f ON f.id=s.file
                 WHERE e.src=?1 AND e.kind=?2 ORDER BY f.path, s.start, s.usr"
            }
            (_, true) => "SELECT src, roles, n FROM edges WHERE dst = ?1 AND kind = ?2",
            (_, false) => "SELECT dst, roles, n FROM edges WHERE src = ?1 AND kind = ?2",
        };
        let mut st = self.conn.prepare_cached(sql)?;
        let rows = st.query_map(params![id, kind as u8], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        rows.collect()
    }

    fn kind_of(&self, id: i64) -> Result<Option<Kind>> {
        self.conn
            .prepare_cached("SELECT kind FROM symbols WHERE id = ?1")?
            .query_row([id], |r| Ok(Kind::from_u8(r.get(0)?)))
            .optional()
    }

    fn target_items(&self, targets: Vec<i64>) -> Result<Vec<Item>> {
        let syms = self.syms(targets.iter().copied())?;
        let mut items: Vec<Item> = targets
            .into_iter()
            .filter_map(|t| Some(item(syms.get(&t)?.clone(), 1, 0)))
            .collect();
        sort_items(&mut items);
        Ok(items)
    }

    pub fn neighborhood(&self, id: i64) -> Result<Option<Neighborhood>> {
        let Some(symbol) = self.sym(id)? else {
            return Ok(None);
        };
        let mut n = Neighborhood {
            symbol,
            members: Vec::new(),
            incoming: Vec::new(),
            outgoing: Vec::new(),
        };
        match n.symbol.kind {
            Kind::Function => self.function(id, &mut n)?,
            Kind::Struct | Kind::Union => self.record(id, &mut n)?,
            Kind::Enum => self.enumeration(id, &mut n)?,
            Kind::Typedef => {
                n.incoming
                    .push(self.plain("users", "Used by", id, EdgeKind::Type, true)?);
                n.outgoing
                    .push(self.plain("aliases", "Alias of", id, EdgeKind::Type, false)?);
            }
            Kind::Macro => {
                n.incoming
                    .push(self.plain("expanded", "Expanded in", id, EdgeKind::Use, true)?);
                n.outgoing.push(self.mentions(&n.symbol)?);
            }
            Kind::File => self.file(id, &mut n)?,
            _ => self.slot(id, &mut n)?,
        }
        n.incoming.retain(|g| !g.items.is_empty());
        n.outgoing.retain(|g| !g.items.is_empty());
        Ok(Some(n))
    }

    fn plain(
        &self,
        key: &'static str,
        title: &'static str,
        id: i64,
        kind: EdgeKind,
        incoming: bool,
    ) -> Result<Group> {
        let edges = self.edges(id, kind, incoming)?;
        let syms = self.syms(edges.iter().map(|e| e.0))?;
        let mut items: Vec<Item> = edges
            .into_iter()
            .filter_map(|(other, roles, count)| Some(item(syms.get(&other)?.clone(), count, roles)))
            .collect();
        sort_items(&mut items);
        Ok(Group::new(key, title, items))
    }

    fn mentions(&self, mac: &Sym) -> Result<Group> {
        let (Some(file), Some(path), Some(line)) = (mac.file, &mac.path, mac.line) else {
            return Ok(Group::new("mentions", "Mentions", Vec::new()));
        };
        let text = read_source(self.root, path).unwrap_or_default();
        let names = macro_body_names(&text, line as usize, &mac.name);
        let mut st = self.conn.prepare_cached(
            "SELECT id, flags, file FROM symbols
             WHERE name = ?1 AND kind IN (?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?;
        let mut ids = Vec::new();
        for name in &names {
            let rows = st.query_map(
                params![
                    name,
                    Kind::Function as u8,
                    Kind::Macro as u8,
                    Kind::Global as u8,
                    Kind::Typedef as u8,
                    Kind::Struct as u8,
                    Kind::Union as u8,
                    Kind::Enum as u8,
                    Kind::Enumerator as u8
                ],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, u8>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                    ))
                },
            )?;
            let mut found = Vec::new();
            for row in rows {
                let (id, flags, at) = row?;
                if id != mac.id && (flags & flag::STATIC == 0 || at == Some(file)) {
                    found.push(id);
                }
            }
            if found.len() > 1 {
                let syms = self.syms(found.iter().copied())?;
                let near = |id: &i64| {
                    let theirs = syms.get(id).and_then(|s| s.path.as_deref()).unwrap_or("");
                    Path::new(path)
                        .components()
                        .zip(Path::new(theirs).components())
                        .take_while(|(a, b)| a == b)
                        .count()
                };
                let best = found.iter().map(near).max().unwrap_or(0);
                found.retain(|id| near(id) == best);
            }
            ids.extend(found);
        }
        let syms = self.syms(ids.iter().copied())?;
        let items = ids
            .into_iter()
            .filter_map(|id| Some(item(syms.get(&id)?.clone(), 1, 0)))
            .collect();
        Ok(Group::new("mentions", "Mentions", items))
    }

    fn function(&self, id: i64, n: &mut Neighborhood) -> Result<()> {
        n.incoming
            .push(self.plain("callers", "Called by", id, EdgeKind::Call, true)?);

        let mut indirect = Vec::new();
        let mut walk = calls::Walk::new(self, true);
        for slot in self.holders(id)? {
            let Some(slot_sym) = self.sym(slot)? else {
                continue;
            };
            for (caller, roles, _) in self.edges(slot, EdgeKind::CallVia, true)? {
                let count = walk.matching(caller, slot, id)?.len();
                if count == 0 {
                    continue;
                }
                if let Some(s) = self.sym(caller)? {
                    let mut it = item(s, count as i64, roles);
                    it.via = Some(slot_sym.clone());
                    indirect.push(it);
                }
            }
        }
        sort_items(&mut indirect);
        n.incoming.push(Group::new(
            "indirect_callers",
            "Called through a pointer by",
            indirect,
        ));

        let mut stored = self.plain("stored", "Stored in", id, EdgeKind::Holds, true)?;
        stored
            .items
            .retain(|i| i.sym.kind == Kind::Field || i.sym.kind == Kind::Global);
        n.incoming.push(stored);

        let mut taken = self.plain("address", "Address taken in", id, EdgeKind::Use, true)?;
        taken.items.retain(|i| i.roles & role::ADDR != 0);
        n.incoming.push(taken);

        n.outgoing
            .push(self.plain("callees", "Calls", id, EdgeKind::Call, false)?);

        let mut via = Vec::new();
        for (slot, roles, count) in self.edges(id, EdgeKind::CallVia, false)? {
            let Some(s) = self.sym(slot)? else { continue };
            let mut it = item(s, count, roles);
            let mut targets = HashSet::new();
            for site in self.call_sites(id, slot)? {
                targets.extend(walk.targets(&site)?.iter().copied());
            }
            it.set_children(self.target_items(targets.into_iter().collect())?);
            via.push(it);
        }
        sort_items(&mut via);
        n.outgoing.push(Group::new(
            "indirect_callees",
            "Calls through pointers",
            via,
        ));

        self.uses(id, n)
    }

    fn uses(&self, id: i64, n: &mut Neighborhood) -> Result<()> {
        let mut records: BTreeMap<i64, Item> = BTreeMap::new();
        let mut globals = Vec::new();
        let mut macros = Vec::new();
        let mut functions = Vec::new();

        for (dst, _, count) in self.edges(id, EdgeKind::Type, false)? {
            let dst = self.type_key(dst)?;
            if let Some(s) = self.sym(dst)? {
                records.entry(dst).or_insert_with(|| item(s, 0, 0)).n += count;
            }
        }
        for (dst, roles, count) in self.edges(id, EdgeKind::Use, false)? {
            let Some(s) = self.sym(dst)? else { continue };
            match s.kind {
                Kind::Field | Kind::Enumerator => {
                    let Some(parent) = self.parent_of(dst)? else {
                        continue;
                    };
                    let parent = self.type_key(parent)?;
                    let Some(p) = self.sym(parent)? else { continue };
                    let entry = records.entry(parent).or_insert_with(|| item(p, 0, 0));
                    entry.n += count;
                    entry.roles |= roles;
                    entry.children.push(item(s, count, roles));
                }
                Kind::Global => globals.push(item(s, count, roles)),
                Kind::Macro => macros.push(item(s, count, roles)),
                Kind::Function if roles & role::ADDR != 0 => functions.push(item(s, count, roles)),
                _ => {}
            }
        }
        let mut records: Vec<Item> = records.into_values().collect();
        for r in &mut records {
            sort_items(&mut r.children);
        }
        sort_items(&mut records);
        sort_items(&mut globals);
        sort_items(&mut macros);
        sort_items(&mut functions);
        n.outgoing
            .push(Group::new("types", "Types and fields", records));
        n.outgoing.push(Group::new("globals", "Globals", globals));
        n.outgoing
            .push(Group::new("references", "Refers to", functions));
        n.outgoing.push(Group::new("macros", "Macros", macros));
        Ok(())
    }

    fn type_key(&self, id: i64) -> Result<i64> {
        let Some(s) = self.sym(id)? else {
            return Ok(id);
        };
        if s.kind != Kind::Typedef {
            return Ok(id);
        }
        let named = ["struct ", "union ", "enum "]
            .iter()
            .any(|p| s.ty.strip_prefix(p) == Some(s.name.as_str()));
        if !named {
            return Ok(id);
        }
        let record = self
            .conn
            .prepare_cached(
                "SELECT id FROM symbols WHERE name = ?1 AND kind IN (?2, ?3, ?4)
                 ORDER BY file IS ?5 DESC, file IS NULL LIMIT 1",
            )?
            .query_row(
                params![
                    s.name,
                    Kind::Struct as u8,
                    Kind::Union as u8,
                    Kind::Enum as u8,
                    s.file
                ],
                |r| r.get(0),
            )
            .optional()?;
        Ok(record.unwrap_or(id))
    }

    fn parent_of(&self, id: i64) -> Result<Option<i64>> {
        Ok(self
            .conn
            .prepare_cached("SELECT parent FROM symbols WHERE id = ?1")?
            .query_row([id], |r| r.get::<_, Option<i64>>(0))
            .optional()?
            .flatten())
    }

    fn children_of(&self, id: i64) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id FROM symbols WHERE parent = ?1 AND kind IN (?2, ?3) ORDER BY line, start",
        )?;
        let rows = st.query_map(
            params![id, Kind::Field as u8, Kind::Enumerator as u8],
            |r| r.get(0),
        )?;
        rows.collect()
    }

    fn record(&self, id: i64, n: &mut Neighborhood) -> Result<()> {
        let fields = self.children_of(id)?;
        let mut users: BTreeMap<i64, Item> = BTreeMap::new();
        let mut pointers = Vec::new();
        for &f in &fields {
            let Some(fs) = self.sym(f)? else { continue };
            let mut member = item(fs.clone(), 0, 0);
            for (user, roles, count) in self.edges(f, EdgeKind::Use, true)? {
                let Some(us) = self.sym(user)? else { continue };
                let entry = users.entry(user).or_insert_with(|| item(us, 0, 0));
                entry.n += count;
                entry.roles |= roles;
                entry.children.push(item(fs.clone(), count, roles));
                member.n += count;
            }
            let targets = self.target_items(self.targets(f)?)?;
            if !targets.is_empty() {
                let mut p = item(fs.clone(), targets.len() as i64, 0);
                p.set_children(targets);
                pointers.push(p);
            }
            n.members.push(member);
        }
        for (user, _, count) in self.edges(id, EdgeKind::Type, true)? {
            let Some(us) = self.sym(user)? else { continue };
            users.entry(user).or_insert_with(|| item(us, 0, 0)).n += count;
        }
        let (aliases, users): (Vec<Item>, Vec<Item>) = users
            .into_values()
            .partition(|i| i.sym.kind == Kind::Typedef);
        let mut users = users;
        sort_items(&mut users);
        n.incoming.push(Group::new("users", "Used by", users));
        n.incoming.push(Group::new("aliases", "Typedefs", aliases));
        n.outgoing
            .push(Group::new("implementations", "Function pointers", pointers));
        n.outgoing
            .push(self.plain("contains", "Refers to types", id, EdgeKind::Type, false)?);
        Ok(())
    }

    fn enumeration(&self, id: i64, n: &mut Neighborhood) -> Result<()> {
        let mut users: BTreeMap<i64, Item> = BTreeMap::new();
        for c in self.children_of(id)? {
            let Some(cs) = self.sym(c)? else { continue };
            let mut member = item(cs.clone(), 0, 0);
            for (user, roles, count) in self.edges(c, EdgeKind::Use, true)? {
                let Some(us) = self.sym(user)? else { continue };
                let entry = users.entry(user).or_insert_with(|| item(us, 0, 0));
                entry.n += count;
                entry.children.push(item(cs.clone(), count, roles));
                member.n += count;
            }
            n.members.push(member);
        }
        let mut users: Vec<Item> = users.into_values().collect();
        sort_items(&mut users);
        n.incoming.push(Group::new("users", "Used by", users));
        n.incoming
            .push(self.plain("typed", "Declared as type by", id, EdgeKind::Type, true)?);
        Ok(())
    }

    fn slot(&self, id: i64, n: &mut Neighborhood) -> Result<()> {
        n.incoming
            .push(self.plain("callers", "Called through by", id, EdgeKind::CallVia, true)?);
        if n.symbol.kind == Kind::Field {
            let mut groups: [Vec<Item>; 4] = Default::default();
            for (src, roles, count) in self.edges(id, EdgeKind::Use, true)? {
                let i = match (roles & role::READ != 0, roles & role::WRITE != 0) {
                    (true, true) => 0,
                    (false, true) => 1,
                    (true, false) => 2,
                    _ => 3,
                };
                if let Some(sym) = self.sym(src)? {
                    groups[i].push(item(sym, count, roles));
                }
            }
            for ((key, title), mut list) in [
                ("updates", "Reads and writes"),
                ("writers", "Writes"),
                ("readers", "Reads"),
                ("addresses", "Takes address"),
            ]
            .into_iter()
            .zip(groups)
            {
                sort_items(&mut list);
                n.incoming.push(Group::new(key, title, list));
            }
        } else {
            n.incoming
                .push(self.plain("users", "Used by", id, EdgeKind::Use, true)?);
        }

        let items = self.target_items(self.targets(id)?)?;
        n.outgoing
            .push(Group::new("targets", "May point to", items));
        if n.symbol.kind == Kind::Global {
            self.uses(id, n)?;
        }
        Ok(())
    }

    fn file(&self, id: i64, n: &mut Neighborhood) -> Result<()> {
        let file: Option<i64> = self
            .conn
            .query_row("SELECT file FROM symbols WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .flatten();
        if let Some(file) = file {
            let mut st = self.conn.prepare_cached(
                "SELECT id FROM symbols WHERE file = ?1 AND parent IS NULL AND kind IN (?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ORDER BY line",
            )?;
            let ids: Vec<i64> = st
                .query_map(
                    params![
                        file,
                        Kind::Function as u8,
                        Kind::Struct as u8,
                        Kind::Union as u8,
                        Kind::Enum as u8,
                        Kind::Typedef as u8,
                        Kind::Global as u8,
                        Kind::Macro as u8
                    ],
                    |r| r.get(0),
                )?
                .collect::<Result<_>>()?;
            let syms = self.syms(ids.iter().copied())?;
            n.members = ids
                .into_iter()
                .filter_map(|i| syms.get(&i).cloned())
                .filter(|s| !s.name.is_empty())
                .map(|s| item(s, 0, 0))
                .collect();
        }
        n.incoming
            .push(self.plain("included_by", "Included by", id, EdgeKind::Include, true)?);
        n.outgoing
            .push(self.plain("includes", "Includes", id, EdgeKind::Include, false)?);
        Ok(())
    }

    pub fn sites(
        &self,
        src: i64,
        dst: i64,
        holds: bool,
        target: Option<i64>,
        mask: u16,
    ) -> Result<Vec<Site>> {
        let mut rows: Vec<(i64, i64, i64, i64, u16)> = Vec::new();
        if let Some(target) = target {
            let mut walk = calls::Walk::new(self, true);
            for site in walk.matching(src, dst, target)? {
                rows.push((site.file, site.line, site.start, 0, role::CALL));
            }
        } else if holds {
            let mut st = self.conn.prepare_cached(
                "SELECT DISTINCT file, line, start, 0, 0 FROM assigns WHERE slot = ?1 AND value = ?2 ORDER BY file, start LIMIT 500",
            )?;
            for r in st.query_map([src, dst], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })? {
                rows.push(r?);
            }
        } else {
            let mut targets = vec![dst];
            if matches!(
                self.kind_of(dst)?,
                Some(Kind::Struct | Kind::Union | Kind::Enum)
            ) {
                targets.extend(self.children_of(dst)?);
            }
            let mut st = self.conn.prepare_cached(
                "SELECT DISTINCT file,line,start,len,role FROM occurrences
                 WHERE symbol=?1 AND container=?2 AND (?3=0 OR role & ?3!=0)
                 ORDER BY file,start LIMIT 500",
            )?;
            for t in targets {
                for r in st.query_map(params![t, src, mask], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })? {
                    rows.push(r?);
                }
            }
        }
        rows.sort_unstable();
        rows.dedup();

        let mut texts: HashMap<i64, (String, Vec<u8>)> = HashMap::new();
        let mut out = Vec::new();
        for (file, line, start, len, roles) in rows {
            let (path, bytes) = match texts.entry(file) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => {
                    let path: String = self.conn.query_row(
                        "SELECT path FROM files WHERE id = ?1",
                        [file],
                        |r| r.get(0),
                    )?;
                    let bytes = read_source(self.root, &path).unwrap_or_default();
                    e.insert((path, bytes))
                }
            };
            out.push(Site {
                roles,
                file,
                path: self.relative(path),
                line,
                start,
                len,
                text: line_at(bytes, start as usize),
            });
        }
        Ok(out)
    }
}

fn item(sym: Sym, n: i64, roles: u16) -> Item {
    Item {
        sym,
        n,
        roles,
        via: None,
        children: Vec::new(),
        more: 0,
    }
}

impl Item {
    fn set_children(&mut self, mut children: Vec<Item>) {
        sort_items(&mut children);
        self.more = children.len().saturating_sub(MAX_TARGETS);
        children.truncate(MAX_TARGETS);
        self.children = children;
    }
}

fn sort_items(items: &mut [Item]) {
    items.sort_by(|a, b| {
        a.sym
            .name
            .cmp(&b.sym.name)
            .then_with(|| a.sym.path.cmp(&b.sym.path))
    });
}

pub fn read_source(root: &Path, path: &str) -> Option<Vec<u8>> {
    let path = crate::compdb::canonical(&root.join(path)).ok()?;
    if !path.starts_with(root) || !path.is_file() {
        return None;
    }
    std::fs::read(path).ok()
}

pub fn relative(root: &Path, path: &str) -> String {
    match Path::new(path).strip_prefix(root) {
        Ok(p) => p
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => path.to_owned(),
    }
}

fn macro_body_names(text: &[u8], line: usize, own: &str) -> Vec<String> {
    let mut start = 0;
    for _ in 1..line {
        match text[start..].iter().position(|&b| b == b'\n') {
            Some(p) => start += p + 1,
            None => return Vec::new(),
        }
    }
    let mut end = start;
    while end < text.len() {
        match text[end..].iter().position(|&b| b == b'\n') {
            Some(p) => {
                let nl = end + p;
                let cont = text[..nl].trim_ascii_end().ends_with(b"\\");
                end = nl + 1;
                if !cont {
                    break;
                }
            }
            None => end = text.len(),
        }
    }
    let src = &text[start..end];

    let mut words: Vec<(usize, &[u8])> = Vec::new();
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        if c == b'/' && src.get(i + 1) == Some(&b'*') {
            i = find(src, i + 2, b"*/").map_or(src.len(), |p| p + 2);
        } else if c == b'/' && src.get(i + 1) == Some(&b'/') {
            i = src[i..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(src.len(), |p| i + p);
        } else if c == b'"' || c == b'\'' {
            i += 1;
            while i < src.len() && src[i] != c && src[i] != b'\n' {
                i += if src[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
        } else if c.is_ascii_digit() {
            while i < src.len()
                && (src[i].is_ascii_alphanumeric() || src[i] == b'.' || src[i] == b'_')
            {
                i += 1;
            }
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let from = i;
            while i < src.len() && (src[i].is_ascii_alphanumeric() || src[i] == b'_') {
                i += 1;
            }
            words.push((from, &src[from..i]));
        } else {
            i += 1;
        }
    }

    let Some(at) = words.iter().position(|&(_, w)| w == b"define") else {
        return Vec::new();
    };
    let Some(&(name_at, name)) = words.get(at + 1) else {
        return Vec::new();
    };
    let mut body = at + 2;
    let mut params: HashSet<&[u8]> = HashSet::new();
    if src.get(name_at + name.len()) == Some(&b'(') {
        let close = src[name_at..]
            .iter()
            .position(|&b| b == b')')
            .map_or(src.len(), |p| name_at + p);
        while let Some(&(pos, w)) = words.get(body) {
            if pos > close {
                break;
            }
            params.insert(w);
            body += 1;
        }
    }
    let mut seen = HashSet::new();
    words[body..]
        .iter()
        .map(|&(_, w)| w)
        .filter(|w| !params.contains(w) && *w != own.as_bytes() && *w != b"__VA_ARGS__")
        .filter(|w| !C_KEYWORDS.contains(&std::str::from_utf8(w).unwrap_or("")))
        .filter_map(|w| std::str::from_utf8(w).ok())
        .filter(|w| seen.insert(*w))
        .map(str::to_owned)
        .collect()
}

fn find(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

const C_KEYWORDS: &[&str] = &[
    "auto",
    "break",
    "case",
    "char",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "struct",
    "switch",
    "typedef",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
    "typeof",
    "__typeof__",
    "defined",
];

fn line_at(text: &[u8], at: usize) -> String {
    let at = at.min(text.len());
    let start = text[..at]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |p| p + 1);
    let end = text[at..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(text.len(), |p| at + p);
    String::from_utf8_lossy(&text[start..end])
        .trim_end()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::macro_body_names;

    #[test]
    fn reads_names_out_of_a_macro_body() {
        let src = b"int x;\n#define kmalloc(size, flags) \\\n\talloc_hooks(kmalloc_noprof(size, flags)) /* k */\nint y;\n";
        assert_eq!(
            macro_body_names(src, 2, "kmalloc"),
            ["alloc_hooks", "kmalloc_noprof"]
        );

        let src = b"#define CHECK (x) do { if (!(x)) panic(\"bad %s\", #x); } while (0)\n";
        assert_eq!(macro_body_names(src, 1, "CHECK"), ["x", "panic"]);

        let src = b"#  define current get_current()\n";
        assert_eq!(macro_body_names(src, 1, "current"), ["get_current"]);
    }
}

#[cfg(test)]
mod navigation {
    use super::*;
    use crate::{compdb, db, indexer};
    #[test]
    fn routes_and_access_modes() {
        let root = std::env::temp_dir().join(format!("callmap-route-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let root = compdb::canonical(&root).unwrap();
        std::fs::write(
            root.join("route.c"),
            r#"
struct ops {void (*run)(void); int state; int *ptr;};
void a(void) {}
void b(void) {}
const struct ops left={.run=a}, right={.run=b};
void update(struct ops *p){p->state++; *p->ptr=2;}
void write_state(struct ops *p){p->state=4;}
int read_state(struct ops *p){return p->state;}
void via(void){left.run();}
void callback(void (*cb)(void)){cb();}
void loop(void){loop(); via();}
void start(void){loop(); via(); callback(a);}
void local(void){const struct ops *p=&left; p->run();}
void chained(void){const struct ops *p=&left; const struct ops *q=p; (*q).run();}
void same_slot(void){
  left.run();
  right.run();
}
void reassigned(int n){const struct ops *p=&left; if(n) p=&right; p->run();}
void change(const struct ops **p);
void escaped(void){const struct ops *p=&left; change(&p); p->run();}
void local_table(void){const struct ops t={.run=b}; t.run();}
void explicit_address(void){(&left)->run();}
void unknown(const struct ops *p){p->run();}
void mixed(const struct ops *p){
  left.run();
  p->run();
}
const struct ops empty={.run=0};
void unset(void){if(empty.run) empty.run();}
void leaf(void) {}
void middle(void){leaf();}
void other(void){middle(); leaf();}
void branch(void){other(); middle(); branch();}
void entry(void){branch(); other();}
void top(void){entry();}
void use_field(struct ops *p){update(p); write_state(p);}
void also(void){a();}
void tie(void){via(); also();}
void stores_and_calls(void){callback(a); a();}
"#,
        )
        .unwrap();
        let db = root.join("index.db");
        indexer::run(
            &indexer::Options {
                root: root.clone(),
                db: db.clone(),
                compdb: None,
                target: None,
                jobs: 1,
                verbose: false,
            },
            None,
        )
        .unwrap();
        let conn = db::open_ro(&db).unwrap();
        let q = Query::new(&conn, &root);
        let id = |name: &str| {
            conn.query_row("SELECT id FROM symbols WHERE name=?1", [name], |r| r.get(0))
                .unwrap()
        };
        let route = |a: &str, b: &str, indirect| q.path(id(a), id(b), indirect).unwrap().unwrap();
        assert_eq!(route("start", "start", false).len(), 1);
        assert!(route("loop", "a", false).is_empty());
        assert!(route("loop", "b", true).is_empty());
        assert_eq!(route("start", "via", false).len(), 2);
        let p = route("loop", "a", true);
        assert_eq!(p.len(), 3);
        assert_eq!(p[1].via.as_ref().unwrap().name, "run");
        assert_eq!(p[1].line, Some(9));
        assert_eq!(route("callback", "a", true).len(), 2);
        assert!(q.path(id("state"), id("a"), false).unwrap().is_none());
        let groups = |name: &str| {
            q.neighborhood(id(name))
                .unwrap()
                .unwrap()
                .incoming
                .into_iter()
                .map(|g| g.key)
                .collect::<Vec<_>>()
        };
        assert_eq!(groups("state"), ["updates", "writers", "readers"]);
        assert_eq!(groups("ptr"), ["readers"]);
        for name in ["local", "chained", "explicit_address"] {
            assert!(route(name, "b", true).is_empty(), "{name} cannot call b");
            assert_eq!(route(name, "a", true).len(), 2, "{name} calls a");
        }
        for name in ["unknown", "escaped", "reassigned"] {
            for target in ["a", "b"] {
                assert_eq!(
                    route(name, target, true).len(),
                    2,
                    "{name} may call {target}"
                );
            }
        }
        assert!(route("local_table", "a", true).is_empty());
        assert_eq!(route("local_table", "b", true).len(), 2);
        assert!(route("unset", "a", true).is_empty());
        assert_eq!(route("same_slot", "a", true)[0].line, Some(16));
        assert_eq!(route("same_slot", "b", true)[0].line, Some(17));
        assert_eq!(route("mixed", "b", true)[0].line, Some(27));
        let path = route("chained", "a", true);
        assert_eq!(path[0].receiver.as_ref().unwrap().name, "left");
        assert_eq!(path[0].evidence.len(), 1);
        assert_eq!(
            serde_json::to_value(&path).unwrap()[0]["evidence"][0]["line"],
            5
        );
        let sites = q
            .sites(id("same_slot"), id("run"), false, Some(id("b")), 0)
            .unwrap();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].line, 17);
        let mixed = |mask| {
            q.sites(id("stores_and_calls"), id("a"), false, None, mask)
                .unwrap()
        };
        assert_eq!(mixed(0).len(), 2);
        assert_eq!(mixed(role::CALL).len(), 1);
        assert_eq!(mixed(role::ADDR).len(), 1);
        assert!(mixed(role::ADDR)[0].start < mixed(role::CALL)[0].start);
        let map = q.neighborhood(id("b")).unwrap().unwrap();
        let callers = &map
            .incoming
            .iter()
            .find(|g| g.key == "indirect_callers")
            .unwrap()
            .items;
        assert!(!callers.iter().any(|i| i.sym.name == "local"));
        assert_eq!(
            callers
                .iter()
                .find(|i| i.sym.name == "same_slot")
                .unwrap()
                .n,
            1
        );
        let paths = q
            .paths(
                id("branch"),
                id("leaf"),
                PathOptions {
                    limit: 5,
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        let names: Vec<_> = paths
            .routes
            .iter()
            .map(|path| {
                path.iter()
                    .map(|hop| hop.sym.name.as_str())
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(names.len(), 3);
        assert_eq!(names[2], ["branch", "other", "middle", "leaf"]);
        assert!(names.contains(&vec!["branch", "middle", "leaf"]));
        assert!(names.contains(&vec!["branch", "other", "leaf"]));
        let paths = q
            .paths(
                id("branch"),
                id("leaf"),
                PathOptions {
                    limit: 5,
                    avoid: vec![id("middle")],
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(paths.routes.len(), 1);
        assert_eq!(paths.routes[0][1].sym.name, "other");
        let paths = q
            .paths(
                id("tie"),
                id("a"),
                PathOptions {
                    indirect: true,
                    limit: 3,
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(paths.routes.len(), 2);
        assert!(paths.routes[0].iter().all(|h| h.via.is_none()));
        assert!(paths.routes[1][1].via.is_some());
        let impact = |name: &str, d, p, f: &str| {
            q.impact(id(name), d, p, f, 0, Access::Any)
                .unwrap()
                .unwrap()
        };
        let leaf = impact("leaf", 4, false, "");
        assert_eq!(
            (leaf.total, leaf.immediate, leaf.possible, leaf.files),
            (5, 2, 0, 1)
        );
        assert_eq!(leaf.levels, [2, 2, 1, 0]);
        assert_eq!(impact("leaf", 1, false, "").total, 2);
        assert_eq!(impact("leaf", 4, false, "entry").matches, 1);
        assert_eq!(impact("state", 3, false, "").levels, [3, 1, 0]);
        assert_eq!(impact("a", 2, true, "tie").rows[0].depth, 2);
        assert!(!impact("a", 2, true, "tie").rows[0].possible);
        assert!(impact("a", 2, true, "chained").rows[0].possible);
        assert_eq!(impact("a", 2, false, "chained").matches, 0);
        drop(conn);
        let _ = std::fs::remove_dir_all(root);
    }
}
