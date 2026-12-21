#![allow(non_upper_case_globals)]

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

use clang_sys::*;

use crate::clang::{Cursor, File, Loc, Tu};
use crate::model::{Kind, flag, role};

pub const NONE: u32 = u32::MAX;

pub struct Symbol {
    pub usr: String,
    pub name: String,
    pub kind: Kind,
    pub parent: u32,
    pub flags: u8,
    pub ty: String,
    pub place: Option<(u32, u32, u32)>,
}

#[derive(Clone, Copy)]
pub struct Occurrence {
    pub receiver: u32,
    pub element: Option<u32>,
    pub start: u32,
    pub len: u32,
    pub line: u32,
    pub symbol: u32,
    pub role: u16,
    pub container: u32,
}

#[derive(Clone, Copy)]
pub struct Assign {
    pub element: Option<u32>,
    pub start: u32,
    pub line: u32,
    pub slot: u32,
    pub value: u32,
    pub container: u32,
}

pub struct ReceiverArg {
    pub slot: u32,
    pub value: u32,
    pub container: u32,
    pub start: u32,
    pub line: u32,
}

#[derive(Default)]
pub struct FileFacts {
    pub path: u32,
    pub shared: bool,
    pub occurrences: Vec<Occurrence>,
    pub assigns: Vec<Assign>,
    pub receivers: Vec<ReceiverArg>,
}

pub struct TuFacts {
    pub paths: Vec<String>,
    pub deps: Vec<u32>,
    pub reached: Vec<u32>,
    pub files: Vec<FileFacts>,
    pub symbols: Vec<Symbol>,
    pub diagnostics: crate::clang::Diagnostics,
}

pub struct Claims {
    pub ambiguous: HashSet<(u8, String)>,
    owners: Mutex<HashMap<String, u32>>,
    rank: HashMap<u32, u32>,
    floor: HashMap<String, u32>,
}

impl Claims {
    pub fn new(
        owners: HashMap<String, u32>,
        rank: HashMap<u32, u32>,
        floor: HashMap<String, u32>,
    ) -> Claims {
        Claims {
            ambiguous: HashSet::new(),
            owners: Mutex::new(owners),
            rank,
            floor,
        }
    }

    fn rank(&self, tu: u32) -> u32 {
        self.rank.get(&tu).copied().unwrap_or(u32::MAX)
    }

    fn claim(&self, path: &str, tu: u32) -> bool {
        let me = self.rank(tu);
        if self.floor.get(path).is_some_and(|&f| f < me) {
            return false;
        }
        let mut owners = self.owners.lock().unwrap();
        match owners.get(path) {
            Some(&owner) if owner == tu => true,
            Some(&owner) if self.rank(owner) < me => false,
            _ => {
                owners.insert(path.to_owned(), tu);
                true
            }
        }
    }

    pub fn owner(&self, path: &str) -> Option<u32> {
        self.owners.lock().unwrap().get(path).copied()
    }
}

#[derive(Clone, Copy)]
struct Ctx {
    container: u32,
    slot: u32,
    role: u16,
    conditional: bool,
}

impl Ctx {
    fn call_role(self) -> u16 {
        if self.conditional {
            role::CALL | role::CONDITIONAL
        } else {
            role::CALL
        }
    }

    fn branch(self) -> Self {
        Self {
            conditional: true,
            ..self
        }
    }

    fn read(self) -> Ctx {
        Ctx {
            slot: NONE,
            role: role::READ,
            ..self
        }
    }

    fn with(self, slot: u32, role: u16) -> Ctx {
        Ctx { slot, role, ..self }
    }
}

#[derive(Clone, Copy)]
struct Table {
    symbol: u32,
    element: Option<u32>,
}

enum Visit {
    Mine(usize),
    Skip,
}

struct Extractor<'a> {
    root: &'a Path,
    claims: &'a Claims,
    tu: &'a Tu,
    unit: u32,

    paths: Vec<String>,
    path_index: HashMap<usize, u32>,
    visit: HashMap<usize, Visit>,
    reached: Vec<u32>,
    files: Vec<FileFacts>,
    sources: Vec<Option<Vec<u8>>>,

    symbols: Vec<Symbol>,
    by_cursor: HashMap<u32, Vec<(Cursor, u32)>>,
    by_usr: HashMap<String, u32>,

    bodies: Vec<Vec<(u32, u32, u32)>>,
    expansions: Vec<(usize, usize)>,
    aliases: HashMap<u32, u32>,
    parameters: HashSet<u32>,
    table: Option<Table>,
}

pub fn extract(tu: &Tu, unit: u32, root: &Path, claims: &Claims) -> TuFacts {
    let mut x = Extractor {
        root,
        claims,
        tu,
        unit,
        paths: Vec::new(),
        path_index: HashMap::new(),
        visit: HashMap::new(),
        reached: Vec::new(),
        files: Vec::new(),
        sources: Vec::new(),
        symbols: Vec::new(),
        by_cursor: HashMap::new(),
        by_usr: HashMap::new(),
        bodies: Vec::new(),
        expansions: Vec::new(),
        aliases: HashMap::new(),
        parameters: HashSet::new(),
        table: None,
    };

    let mut deps = tu
        .includes()
        .into_iter()
        .map(|f| x.path_of(f))
        .collect::<Vec<_>>();

    let top = Ctx {
        conditional: false,
        container: NONE,
        slot: NONE,
        role: role::READ,
    };
    for c in tu.cursor().children() {
        if c.kind() == CXCursor_InclusionDirective {
            let file = c.included_file();
            if !file.is_null() {
                deps.push(x.path_of(file));
            }
        }
        let Some(loc) = c.location() else { continue };
        if !x.mine(loc.file) {
            continue;
        }
        match c.kind() {
            CXCursor_MacroDefinition => x.macro_definition(c, loc),
            CXCursor_MacroExpansion => x.macro_expansion(c, loc),
            CXCursor_InclusionDirective => x.inclusion(c, loc),
            _ => x.walk(c, top),
        }
    }
    deps.sort_unstable();
    deps.dedup();
    x.attach_expansions();
    x.bind_receivers();

    TuFacts {
        paths: x.paths,
        deps,
        reached: x.reached,
        files: x.files,
        symbols: x.symbols,
        diagnostics: tu.diagnostics(),
    }
}

impl Extractor<'_> {
    fn path_of(&mut self, file: File) -> u32 {
        if let Some(&i) = self.path_index.get(&file.key()) {
            return i;
        }
        let i = self.paths.len() as u32;
        self.paths.push(file.path());
        self.path_index.insert(file.key(), i);
        i
    }

    fn inside_root(&mut self, file: File) -> bool {
        let p = self.path_of(file);
        Path::new(&self.paths[p as usize]).starts_with(self.root)
    }

    fn slot_for(&mut self, file: File) -> Option<usize> {
        if file.is_null() {
            return None;
        }
        if let Some(v) = self.visit.get(&file.key()) {
            return match v {
                Visit::Mine(i) => Some(*i),
                Visit::Skip => None,
            };
        }
        let p = self.path_of(file);
        let shared = !self.tu.is_guarded(file);
        let inside = self.inside_root(file);
        if inside && !shared {
            self.reached.push(p);
        }
        let take = inside && (shared || self.claims.claim(&self.paths[p as usize], self.unit));
        let v = if take {
            self.files.push(FileFacts {
                path: p,
                shared,
                ..Default::default()
            });
            self.sources.push(None);
            self.bodies.push(Vec::new());
            Visit::Mine(self.files.len() - 1)
        } else {
            Visit::Skip
        };
        let out = match v {
            Visit::Mine(i) => Some(i),
            Visit::Skip => None,
        };
        self.visit.insert(file.key(), v);
        out
    }

    fn mine(&mut self, file: File) -> bool {
        self.slot_for(file).is_some()
    }

    fn source(&mut self, slot: usize) -> &[u8] {
        if self.sources[slot].is_none() {
            let path = &self.paths[self.files[slot].path as usize];
            self.sources[slot] = Some(std::fs::read(path).unwrap_or_default());
        }
        self.sources[slot].as_deref().unwrap()
    }

    fn occur(&mut self, at: Loc, name: &str, symbol: u32, role: u16, container: u32) {
        self.record(at, name, symbol, role, container, None);
    }

    fn record(
        &mut self,
        at: Loc,
        name: &str,
        symbol: u32,
        mut role: u16,
        container: u32,
        table: Option<Table>,
    ) {
        let Some(slot) = self.slot_for(at.file) else {
            return;
        };
        let start = at.offset as usize;
        let text = self.source(slot);
        let len = if text.get(start..start + name.len()) == Some(name.as_bytes()) {
            name.len()
        } else {
            role |= role::MACRO;
            ident_len(text, start)
        };
        self.files[slot].occurrences.push(Occurrence {
            receiver: table.map_or(NONE, |t| t.symbol),
            element: table.and_then(|t| t.element),
            start: at.offset,
            len: len as u32,
            line: at.line,
            symbol,
            role,
            container,
        });
    }

    fn assign(&mut self, at: Option<Loc>, slot: u32, value: u32, container: u32) {
        if slot == NONE || value == NONE || slot == value {
            return;
        }
        let Some(at) = at else { return };
        let Some(i) = self.slot_for(at.file) else {
            return;
        };
        self.files[i].assigns.push(Assign {
            start: at.offset,
            line: at.line,
            slot,
            value,
            container: self.table.map_or(container, |t| t.symbol),
            element: self.table.and_then(|t| t.element),
        });
    }

    fn symbol(&mut self, c: Cursor) -> u32 {
        let c = c.canonical();
        let h = c.hash();
        if let Some(list) = self.by_cursor.get(&h) {
            if let Some(&(_, id)) = list.iter().find(|(k, _)| k.same(c)) {
                return id;
            }
        }
        let id = self.new_symbol(c);
        self.by_cursor.entry(h).or_default().push((c, id));
        id
    }

    fn new_symbol(&mut self, c: Cursor) -> u32 {
        let kind = match kind_of(c) {
            Some(k) => k,
            None => return NONE,
        };
        let (mut usr, name, parent) = match kind {
            Kind::Param => {
                let func = c.semantic_parent();
                let index = (0..func.arg_count().max(0) as u32).find(|&i| func.arg(i).same(c));
                match index {
                    Some(i) if func.kind() == CXCursor_FunctionDecl => {
                        let owner = self.symbol(func);
                        (
                            param_usr(&self.symbols[owner as usize].usr, i),
                            c.spelling(),
                            owner,
                        )
                    }
                    _ => (c.usr(), c.spelling(), NONE),
                }
            }
            Kind::Field | Kind::Enumerator => {
                let parent = self.symbol(c.semantic_parent());
                (c.usr(), c.spelling(), parent)
            }
            Kind::Struct | Kind::Union | Kind::Enum
                if c.is_anonymous() || c.spelling().is_empty() =>
            {
                (c.usr(), String::new(), NONE)
            }
            _ => (c.usr(), c.spelling(), NONE),
        };
        if usr.is_empty() {
            return NONE;
        }
        let anchor = match kind {
            Kind::Function | Kind::Global if c.is_static() => Some(c),
            Kind::Function | Kind::Global
                if !self.claims.ambiguous.is_empty()
                    && self.claims.ambiguous.contains(&(kind as u8, name.clone())) =>
            {
                c.definition()
            }
            Kind::Struct | Kind::Union | Kind::Enum => c.definition().or(Some(c)),
            Kind::Local | Kind::Field | Kind::Enumerator | Kind::Typedef | Kind::Macro => Some(c),
            _ => None,
        };
        if let Some(loc) = anchor.and_then(Cursor::location) {
            let path = self.path_of(loc.file);
            usr.push('#');
            usr.push_str(&self.paths[path as usize]);
        }
        if let Some(&id) = self.by_usr.get(&usr) {
            if kind == Kind::Param && preferred_name(&name, &self.symbols[id as usize].name) {
                self.symbols[id as usize].name = name;
            }
            if self.symbols[id as usize].place.is_none() {
                let (flags, place) = self.locate(c, kind);
                let s = &mut self.symbols[id as usize];
                s.flags |= flags;
                s.place = place;
            }
            return id;
        }

        let (flags, place) = self.locate(c, kind);
        let ty = match kind {
            Kind::Function | Kind::Field | Kind::Global | Kind::Param | Kind::Local => {
                c.type_spelling()
            }
            Kind::Typedef => c.typedef_target(),
            _ => String::new(),
        };

        let id = self.symbols.len() as u32;
        self.symbols.push(Symbol {
            usr: usr.clone(),
            name,
            kind,
            parent,
            flags,
            ty,
            place,
        });
        self.by_usr.insert(usr, id);
        id
    }

    fn locate(&mut self, c: Cursor, kind: Kind) -> (u8, Option<(u32, u32, u32)>) {
        let def = match kind {
            Kind::Param => param_in_definition(c),
            _ => c.definition(),
        };
        let anchor = def.unwrap_or(c);
        let mut flags = 0;
        if def.is_some() {
            flags |= flag::DEFINED;
        }
        if matches!(kind, Kind::Function | Kind::Global) && anchor.is_static() {
            flags |= flag::STATIC;
        }
        if kind == Kind::Macro && anchor.is_macro_function_like() {
            flags |= flag::FUNCTION_LIKE;
        }
        let place = anchor.location().map(|l| {
            if !self.inside_root(l.file) {
                flags |= flag::EXTERNAL;
            }
            (self.path_of(l.file), l.line, l.offset)
        });
        (flags, place)
    }

    fn param_slot(&mut self, func: u32, index: u32, decl: Cursor) -> u32 {
        let usr = param_usr(&self.symbols[func as usize].usr, index);
        let arg = (index < decl.arg_count().max(0) as u32).then(|| decl.arg(index));
        let name = arg
            .map(|a| a.spelling())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("arg{}", index + 1));
        if let Some(&id) = self.by_usr.get(&usr) {
            if preferred_name(&name, &self.symbols[id as usize].name) {
                self.symbols[id as usize].name = name;
            }
            return id;
        }
        let ty = arg.map(|a| a.type_spelling()).unwrap_or_default();
        let place = arg
            .and_then(|a| a.location())
            .map(|l| (self.path_of(l.file), l.line, l.offset));
        let id = self.symbols.len() as u32;
        self.symbols.push(Symbol {
            usr: usr.clone(),
            name,
            kind: Kind::Param,
            parent: func,
            flags: 0,
            ty,
            place,
        });
        self.by_usr.insert(usr, id);
        id
    }

    fn local_spelling(&self, declaration: Cursor, id: u32) -> String {
        let symbol = &self.symbols[id as usize];
        if symbol.kind == Kind::Param {
            declaration.spelling()
        } else {
            symbol.name.clone()
        }
    }

    fn declare(&mut self, c: Cursor, container: u32) -> u32 {
        let id = self.symbol(c);
        if id != NONE {
            if let Some(loc) = c.location() {
                let r = if c.is_definition() {
                    role::DEF
                } else {
                    role::DECL
                };
                let name = self.local_spelling(c, id);
                if !name.is_empty() {
                    self.occur(loc, &name, id, r, container);
                }
            }
        }
        id
    }

    fn walk(&mut self, c: Cursor, ctx: Ctx) {
        match c.kind() {
            CXCursor_FunctionDecl => self.function(c),
            CXCursor_StructDecl | CXCursor_UnionDecl | CXCursor_EnumDecl => {
                let id = self.declare(c, ctx.container);
                let in_function = ctx.container != NONE
                    && self.symbols[ctx.container as usize].kind == Kind::Function;
                let nameless = id != NONE && self.symbols[id as usize].name.is_empty();
                let inner = if id == NONE || (in_function && nameless) {
                    ctx.container
                } else {
                    id
                };
                for k in c.children() {
                    self.walk(
                        k,
                        Ctx {
                            container: inner,
                            conditional: ctx.conditional,
                            slot: NONE,
                            role: role::READ,
                        },
                    );
                }
            }
            CXCursor_FieldDecl | CXCursor_EnumConstantDecl => {
                let owner = ctx.container;
                self.declare(c, owner);
                self.children(c, ctx.read());
            }
            CXCursor_TypedefDecl => {
                let id = self.declare(c, ctx.container);
                self.children(
                    c,
                    Ctx {
                        container: id,
                        conditional: ctx.conditional,
                        slot: NONE,
                        role: role::READ,
                    },
                );
            }
            CXCursor_VarDecl => self.variable(c, ctx),
            CXCursor_ParmDecl => {
                self.declare(c, ctx.container);
                self.children(c, ctx.read());
            }
            CXCursor_TypeRef => {
                if let (Some(r), Some(loc)) = (c.referenced(), c.location()) {
                    let id = self.symbol(r);
                    if id != NONE {
                        let name = self.symbols[id as usize].name.clone();
                        self.occur(loc, &name, id, role::TYPE, ctx.container);
                    }
                }
            }
            CXCursor_MemberRef => {
                if let (Some(r), Some(loc)) = (c.referenced(), c.location()) {
                    let id = self.symbol(r);
                    if id != NONE {
                        let name = self.symbols[id as usize].name.clone();
                        self.occur(loc, &name, id, ctx.role, ctx.container);
                    }
                }
            }
            CXCursor_DeclRefExpr => self.reference(c, ctx, None),
            CXCursor_MemberRefExpr => {
                self.reference(c, ctx, None);
                self.children(c, ctx.read());
            }
            CXCursor_CompoundStmt => {
                let mut previous = None;
                for stmt in c.children() {
                    if stmt.kind() == CXCursor_CallExpr {
                        self.call(stmt, ctx, previous);
                    } else {
                        self.walk(stmt, ctx);
                    }
                    previous = Some(stmt);
                }
            }
            CXCursor_CallExpr => self.call(c, ctx, None),
            CXCursor_BinaryOperator => self.binary(c, ctx),
            CXCursor_CompoundAssignOperator => {
                let kids = c.children();
                if let [lhs, rhs] = kids.as_slice() {
                    self.walk(*lhs, ctx.with(NONE, role::READ | role::WRITE));
                    self.walk(*rhs, ctx.read());
                }
            }
            CXCursor_UnaryOperator => {
                let r = match c.unary_op() {
                    CXUnaryOperator_PostInc
                    | CXUnaryOperator_PostDec
                    | CXUnaryOperator_PreInc
                    | CXUnaryOperator_PreDec => role::READ | role::WRITE,
                    CXUnaryOperator_AddrOf => role::ADDR,
                    CXUnaryOperator_Deref if ctx.role & role::CALL != 0 => role::CALL,
                    CXUnaryOperator_Deref => role::READ,
                    _ => role::READ,
                };
                let slot = if c.unary_op() == CXUnaryOperator_AddrOf {
                    ctx.slot
                } else {
                    NONE
                };
                self.children(c, ctx.with(slot, r));
            }
            CXCursor_ConditionalOperator
            | CXCursor_IfStmt
            | CXCursor_WhileStmt
            | CXCursor_SwitchStmt => {
                let body = if c.kind() == CXCursor_ConditionalOperator {
                    ctx
                } else {
                    ctx.read()
                };
                for (i, k) in c.children().into_iter().enumerate() {
                    self.walk(k, if i == 0 { ctx.read() } else { body.branch() });
                }
            }
            CXCursor_ForStmt => {
                let children = c.children();
                if let Some((body, setup)) = children.split_last() {
                    for &expr in setup {
                        self.walk(expr, ctx.read());
                    }
                    self.walk(*body, ctx.read().branch());
                }
            }
            CXCursor_ArraySubscriptExpr => {
                if ctx.role & role::CALL != 0 {
                    if let Some((base, index)) = table_subscript(c) {
                        self.reference(base, ctx, index.constant_index());
                        self.walk(index, ctx.read());
                        return;
                    }
                }
                for k in c.children() {
                    let ty = strip(k).map(Cursor::type_kind);
                    let base = matches!(
                        ty,
                        Some(CXType_ConstantArray | CXType_IncompleteArray | CXType_VariableArray)
                    );
                    let forward =
                        base || (ty == Some(CXType_Pointer) && ctx.role & role::CALL != 0);
                    self.walk(k, if forward { ctx } else { ctx.read() });
                }
            }
            CXCursor_UnaryExpr => {
                let kids = c.children();
                for (i, k) in kids.iter().enumerate() {
                    if kids[..i].iter().any(|old| old.same(*k)) {
                        continue;
                    }
                    if k.type_kind() == CXType_VariableArray
                        || kids[i + 1..].iter().any(|other| other.same(*k))
                    {
                        self.walk(*k, ctx.read());
                    } else {
                        self.unevaluated(*k, ctx);
                    }
                }
            }
            CXCursor_InitListExpr => self.init_list(c, ctx),
            CXCursor_ParenExpr
            | CXCursor_CStyleCastExpr
            | CXCursor_UnexposedExpr
            | CXCursor_CompoundLiteralExpr => self.children(c, ctx),
            _ => self.children(c, ctx.read()),
        }
    }

    fn unevaluated(&mut self, c: Cursor, ctx: Ctx) {
        match c.kind() {
            CXCursor_TypeRef => return self.walk(c, ctx.read()),
            CXCursor_DeclRefExpr | CXCursor_MemberRefExpr | CXCursor_MemberRef => {
                if let (Some(r), Some(loc)) = (c.referenced(), c.location()) {
                    let id = self.symbol(r);
                    if id != NONE {
                        self.occur(loc, &r.spelling(), id, 0, NONE);
                    }
                }
            }
            _ => {}
        }
        for k in c.children() {
            self.unevaluated(k, ctx);
        }
    }

    fn children(&mut self, c: Cursor, ctx: Ctx) {
        for k in c.children() {
            self.walk(k, ctx);
        }
    }

    fn function(&mut self, c: Cursor) {
        let id = self.declare(c, NONE);
        if c.is_definition() && id != NONE {
            if let Some((a, b)) = c.extent() {
                if a.file == b.file {
                    if let Some(slot) = self.slot_for(a.file) {
                        self.bodies[slot].push((a.offset, b.offset, id));
                    }
                }
            }
        }
        let ctx = Ctx {
            conditional: false,
            container: id,
            slot: NONE,
            role: role::READ,
        };
        self.children(c, ctx);
    }

    fn variable(&mut self, c: Cursor, ctx: Ctx) {
        let id = self.declare(c, ctx.container);
        let global = id != NONE && self.symbols[id as usize].kind == Kind::Global;
        let container = if global { id } else { ctx.container };
        let previous = self.table.take();
        if id != NONE {
            if c.const_table() || c.const_record() {
                self.table = Some(Table {
                    symbol: id,
                    element: None,
                });
            } else if !global && c.points_to_record() && c.has_local_storage() {
                if let Some(base) = c.initializer().and_then(|init| self.receiver(init)) {
                    self.aliases.insert(id, base);
                }
            }
        }
        for k in c.children() {
            match k.kind() {
                CXCursor_TypeRef => self.walk(
                    k,
                    Ctx {
                        container,
                        conditional: ctx.conditional,
                        slot: NONE,
                        role: role::READ,
                    },
                ),
                _ => self.walk(
                    k,
                    Ctx {
                        container,
                        conditional: ctx.conditional,
                        slot: id,
                        role: role::READ,
                    },
                ),
            }
        }
        self.table = previous;
    }

    fn receiver(&mut self, expr: Cursor) -> Option<u32> {
        let mut base = strip(expr)?;
        while base.kind() == CXCursor_UnaryOperator
            && matches!(
                base.unary_op(),
                CXUnaryOperator_AddrOf | CXUnaryOperator_Deref
            )
        {
            base = strip(*base.children().first()?)?;
        }
        if base.kind() != CXCursor_DeclRefExpr {
            return None;
        }
        let decl = base.referenced()?;
        if decl.kind() == CXCursor_ParmDecl && decl.points_to_const_record() {
            let id = self.symbol(decl);
            if id != NONE {
                self.parameters.insert(id);
                return Some(id);
            }
        }
        if decl.kind() != CXCursor_VarDecl {
            return None;
        }
        let id = self.symbol(decl);
        (id != NONE && (decl.const_record() || self.aliases.contains_key(&id))).then_some(id)
    }

    fn bind_receivers(&mut self) {
        if self.aliases.is_empty() && self.parameters.is_empty() {
            return;
        }
        let mut unstable = HashSet::new();
        for file in &self.files {
            for o in &file.occurrences {
                if o.role & (role::WRITE | role::ADDR) != 0
                    && (self.aliases.contains_key(&o.symbol) || self.parameters.contains(&o.symbol))
                {
                    unstable.insert(o.symbol);
                }
            }
        }
        let resolve = |mut id| {
            while id != NONE {
                if unstable.contains(&id) {
                    return NONE;
                }
                let Some(&next) = self.aliases.get(&id) else {
                    break;
                };
                id = next;
            }
            id
        };
        for file in &mut self.files {
            for o in &mut file.occurrences {
                if o.receiver != NONE {
                    o.receiver = resolve(o.receiver);
                }
            }
            for arg in &mut file.receivers {
                arg.value = resolve(arg.value);
            }
        }
    }

    fn field_table(&mut self, c: Cursor) -> Option<Table> {
        let base = strip(*c.children().first()?)?;
        if let Some((array, index)) = table_subscript(base) {
            let symbol = self.symbol(array.referenced()?);
            return (symbol != NONE).then(|| Table {
                symbol,
                element: index.constant_index(),
            });
        }
        self.receiver(base).map(|symbol| Table {
            symbol,
            element: None,
        })
    }

    fn reference(&mut self, c: Cursor, ctx: Ctx, element: Option<u32>) {
        let Some(r) = c.referenced() else { return };
        let Some(loc) = c.location() else { return };
        let id = self.symbol(r);
        if id == NONE {
            return;
        }
        let kind = self.symbols[id as usize].kind;
        let name = self.local_spelling(r, id);
        let calling = ctx.role & role::CALL != 0;
        match kind {
            Kind::Function if calling => {
                self.occur(loc, &name, id, ctx.call_role(), ctx.container);
            }
            Kind::Function => {
                self.occur(loc, &name, id, role::ADDR, ctx.container);
                self.assign(Some(loc), ctx.slot, id, ctx.container);
            }
            k if k.is_slot() => {
                let table = if calling && kind == Kind::Field {
                    self.field_table(c)
                } else {
                    element.map(|i| Table {
                        symbol: id,
                        element: Some(i),
                    })
                };
                let role = if calling { ctx.call_role() } else { ctx.role };
                self.record(loc, &name, id, role, ctx.container, table);
                if !calling && ctx.slot != NONE && c.is_function_pointer() {
                    self.assign(Some(loc), ctx.slot, id, ctx.container);
                }
            }
            _ => self.occur(loc, &name, id, role::READ, ctx.container),
        }
    }

    fn bound_call(&mut self, prior: Cursor, callee: Cursor, ctx: Ctx) -> Option<()> {
        let expr = strip(callee)?;
        if expr.kind() != CXCursor_DeclRefExpr {
            return None;
        }
        let decl = expr.referenced()?;
        if !matches!(decl.kind(), CXCursor_ParmDecl | CXCursor_VarDecl)
            || !decl.is_function_pointer()
            || decl.is_volatile()
            || (decl.kind() == CXCursor_VarDecl && !decl.has_local_storage())
        {
            return None;
        }
        let rhs = match prior.kind() {
            CXCursor_BinaryOperator if prior.binary_op() == CXBinaryOperator_Assign => {
                let pair = prior.children();
                let [lhs, rhs] = pair.as_slice() else {
                    return None;
                };
                let lhs = strip(*lhs)?;
                if lhs.kind() != CXCursor_DeclRefExpr || !lhs.referenced()?.same(decl) {
                    return None;
                }
                *rhs
            }
            CXCursor_DeclStmt if matches!(prior.children().as_slice(), [var] if var.same(decl)) => {
                decl.initializer()?
            }
            _ => return None,
        };
        let mut value = strip(rhs)?;
        if value.kind() == CXCursor_UnaryOperator && value.unary_op() == CXUnaryOperator_AddrOf {
            value = strip(*value.children().first()?)?;
        }
        let function = value.referenced()?;
        if value.kind() != CXCursor_DeclRefExpr || function.kind() != CXCursor_FunctionDecl {
            return None;
        }
        let slot = self.symbol(decl);
        let symbol = self.symbol(function);
        if slot == NONE || symbol == NONE {
            return None;
        }
        self.record(
            expr.location()?,
            &decl.spelling(),
            slot,
            ctx.call_role(),
            ctx.container,
            Some(Table {
                symbol,
                element: None,
            }),
        );
        Some(())
    }

    fn call(&mut self, c: Cursor, ctx: Ctx, previous: Option<Cursor>) {
        let kids = c.children();
        let Some((callee, args)) = kids.split_first() else {
            return;
        };
        if !args.is_empty()
            || previous
                .and_then(|p| self.bound_call(p, *callee, ctx))
                .is_none()
        {
            self.walk(*callee, ctx.with(NONE, role::CALL));
        }

        let target = strip(*callee)
            .filter(|e| e.kind() == CXCursor_DeclRefExpr)
            .and_then(|e| e.referenced())
            .filter(|d| d.kind() == CXCursor_FunctionDecl);
        let target_id = target.map(|d| self.symbol(d)).unwrap_or(NONE);

        for (i, arg) in args.iter().enumerate() {
            let slot = match target {
                Some(decl)
                    if target_id != NONE
                        && arg.is_function_pointer()
                        && i < decl.arg_count().max(0) as usize
                        && decl.arg(i as u32).is_function_pointer() =>
                {
                    self.param_slot(target_id, i as u32, decl)
                }
                Some(decl)
                    if target_id != NONE
                        && ctx.container != NONE
                        && arg.points_to_const_record()
                        && i < decl.arg_count().max(0) as usize
                        && decl.arg(i as u32).points_to_const_record() =>
                {
                    if let Some(loc) = arg.location() {
                        if let Some(file) = self.slot_for(loc.file) {
                            let slot = self.param_slot(target_id, i as u32, decl);
                            let value = self.receiver(*arg).unwrap_or(NONE);
                            self.files[file].receivers.push(ReceiverArg {
                                slot,
                                value,
                                container: ctx.container,
                                start: loc.offset,
                                line: loc.line,
                            });
                        }
                    }
                    NONE
                }
                _ => NONE,
            };
            self.walk(*arg, ctx.with(slot, role::READ));
        }
    }

    fn binary(&mut self, c: Cursor, ctx: Ctx) {
        let kids = c.children();
        let [lhs, rhs] = kids.as_slice() else {
            return self.children(c, ctx.read());
        };
        match c.binary_op() {
            CXBinaryOperator_Assign => {
                let slot = self.slot_of(*lhs);
                self.walk(*lhs, ctx.with(NONE, role::WRITE));
                self.walk(*rhs, ctx.with(slot, role::READ));
            }
            CXBinaryOperator_LAnd | CXBinaryOperator_LOr => {
                self.walk(*lhs, ctx.read());
                self.walk(*rhs, ctx.read().branch());
            }
            CXBinaryOperator_Comma => {
                self.walk(*lhs, ctx.read());
                self.walk(*rhs, ctx);
            }
            _ => {
                self.walk(*lhs, ctx.read());
                self.walk(*rhs, ctx.read());
            }
        }
    }

    fn slot_of(&mut self, e: Cursor) -> u32 {
        let Some(e) = strip(e) else { return NONE };
        match e.kind() {
            CXCursor_DeclRefExpr | CXCursor_MemberRefExpr => match e.referenced() {
                Some(r)
                    if matches!(
                        r.kind(),
                        CXCursor_VarDecl | CXCursor_ParmDecl | CXCursor_FieldDecl
                    ) =>
                {
                    self.symbol(r)
                }
                _ => NONE,
            },
            CXCursor_ArraySubscriptExpr => match e.children().first() {
                Some(base) => self.slot_of(*base),
                None => NONE,
            },
            CXCursor_UnaryOperator if e.unary_op() == CXUnaryOperator_Deref => {
                match e.children().first() {
                    Some(inner) => self.slot_of(*inner),
                    None => NONE,
                }
            }
            _ => NONE,
        }
    }

    fn init_list(&mut self, c: Cursor, ctx: Ctx) {
        let kids = c.children();
        if c.type_kind() != CXType_Record {
            let previous = self.table;
            let indexed = previous.is_some_and(|t| t.symbol == ctx.slot) && c.const_table();
            let mut next = Some(0);
            for k in kids {
                let value = if let Some((designators, value)) = designated(k) {
                    if indexed {
                        next = match designators.as_slice() {
                            [index] => index.constant_index(),
                            _ => None,
                        };
                    }
                    for d in designators {
                        self.walk(d, ctx.read());
                    }
                    value
                } else {
                    k
                };
                if indexed {
                    self.table = Some(Table {
                        symbol: ctx.slot,
                        element: next,
                    });
                    next = next.and_then(|i| i.checked_add(1));
                }
                self.walk(value, ctx);
            }
            self.table = previous;
            return;
        }

        let fields = c.record_fields();
        let mut next = 0;
        for k in kids {
            match designated(k) {
                Some((designators, value)) => {
                    let mut slot = ctx.slot;
                    for (i, d) in designators.iter().enumerate() {
                        if d.kind() == CXCursor_MemberRef {
                            self.walk(*d, ctx.with(NONE, role::WRITE));
                            if let Some(f) = d.referenced() {
                                slot = self.symbol(f);
                                if i == 0 {
                                    if let Some(pos) = fields.iter().position(|x| x.same(f)) {
                                        next = pos + 1;
                                    }
                                }
                            }
                        } else {
                            self.walk(*d, ctx.read());
                        }
                    }
                    self.walk(value, ctx.with(slot, role::READ));
                }
                None => {
                    let slot = fields.get(next).map(|f| self.symbol(*f)).unwrap_or(NONE);
                    next += 1;
                    self.walk(k, ctx.with(slot, role::READ));
                }
            }
        }
    }

    fn macro_definition(&mut self, c: Cursor, loc: Loc) {
        let id = self.symbol(c);
        if id != NONE {
            let name = self.symbols[id as usize].name.clone();
            self.occur(loc, &name, id, role::DEF, NONE);
        }
    }

    fn macro_expansion(&mut self, c: Cursor, loc: Loc) {
        let Some(def) = c.referenced() else { return };
        let id = self.symbol(def);
        if id == NONE {
            return;
        }
        let name = self.symbols[id as usize].name.clone();
        self.occur(loc, &name, id, role::EXPAND, NONE);
        if let Some(slot) = self.slot_for(loc.file) {
            self.expansions
                .push((slot, self.files[slot].occurrences.len() - 1));
        }
    }

    fn inclusion(&mut self, c: Cursor, loc: Loc) {
        let target = c.included_file();
        if target.is_null() {
            return;
        }
        let Some(slot) = self.slot_for(loc.file) else {
            return;
        };
        let to = self.file_symbol(target);
        let from = self.file_symbol(loc.file);
        let text = self.source(slot);
        let Some((start, len)) = include_span(text, loc.offset as usize) else {
            return;
        };
        self.files[slot].occurrences.push(Occurrence {
            receiver: NONE,
            element: None,
            start: start as u32,
            len: len as u32,
            line: loc.line,
            symbol: to,
            role: role::INCLUDE,
            container: from,
        });
    }

    fn file_symbol(&mut self, file: File) -> u32 {
        let p = self.path_of(file);
        let path = self.paths[p as usize].clone();
        let usr = format!("file:{path}");
        if let Some(&id) = self.by_usr.get(&usr) {
            return id;
        }
        let mut flags = 0;
        if !self.inside_root(file) {
            flags |= flag::EXTERNAL;
        }
        let name = Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let id = self.symbols.len() as u32;
        self.symbols.push(Symbol {
            usr: usr.clone(),
            name,
            kind: Kind::File,
            parent: NONE,
            flags,
            ty: String::new(),
            place: Some((p, 1, 0)),
        });
        self.by_usr.insert(usr, id);
        id
    }

    fn attach_expansions(&mut self) {
        for bodies in &mut self.bodies {
            bodies.sort_unstable();
        }
        for &(slot, i) in &self.expansions {
            let occ = &mut self.files[slot].occurrences[i];
            let bodies = &self.bodies[slot];
            let at = bodies.partition_point(|b| b.0 <= occ.start);
            if at > 0 {
                let (start, end, id) = bodies[at - 1];
                if start <= occ.start && occ.start < end {
                    occ.container = id;
                }
            }
        }
    }
}

fn kind_of(c: Cursor) -> Option<Kind> {
    Some(match c.kind() {
        CXCursor_FunctionDecl => Kind::Function,
        CXCursor_StructDecl => Kind::Struct,
        CXCursor_UnionDecl => Kind::Union,
        CXCursor_EnumDecl => Kind::Enum,
        CXCursor_EnumConstantDecl => Kind::Enumerator,
        CXCursor_FieldDecl => Kind::Field,
        CXCursor_TypedefDecl => Kind::Typedef,
        CXCursor_VarDecl if c.has_local_storage() => Kind::Local,
        CXCursor_VarDecl => {
            if c.semantic_parent().kind() == CXCursor_FunctionDecl {
                Kind::Local
            } else {
                Kind::Global
            }
        }
        CXCursor_ParmDecl => Kind::Param,
        CXCursor_MacroDefinition => Kind::Macro,
        _ => return None,
    })
}

fn param_in_definition(c: Cursor) -> Option<Cursor> {
    let func = c.semantic_parent();
    let def = func.definition()?;
    let i = (0..func.arg_count().max(0) as u32).find(|&i| func.arg(i).same(c))?;
    (i < def.arg_count().max(0) as u32).then(|| def.arg(i))
}

pub fn preferred_name(new: &str, old: &str) -> bool {
    let made_up = |n: &str| {
        n.strip_prefix("arg")
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    };
    (old.is_empty(), made_up(old), old) > (new.is_empty(), made_up(new), new)
}

fn param_usr(func_usr: &str, index: u32) -> String {
    format!("{func_usr}@arg{index}")
}

fn strip(mut e: Cursor) -> Option<Cursor> {
    loop {
        match e.kind() {
            CXCursor_ParenExpr | CXCursor_CStyleCastExpr | CXCursor_UnexposedExpr => {
                let kids = e.children();
                if kids.len() != 1 {
                    return Some(e);
                }
                e = kids[0];
            }
            _ => return Some(e),
        }
    }
}

fn table_subscript(c: Cursor) -> Option<(Cursor, Cursor)> {
    if c.kind() != CXCursor_ArraySubscriptExpr {
        return None;
    }
    let kids = c.children();
    let [base, index] = kids.as_slice() else {
        return None;
    };
    let base = strip(*base)?;
    if base.kind() != CXCursor_DeclRefExpr || !base.referenced()?.const_table() {
        return None;
    }
    Some((base, *index))
}

fn designated(c: Cursor) -> Option<(Vec<Cursor>, Cursor)> {
    if c.kind() != CXCursor_UnexposedExpr {
        return None;
    }
    let mut kids = c.children();
    if kids.len() < 2 {
        return None;
    }
    let value = kids.pop().unwrap();
    Some((kids, value))
}

fn ident_len(text: &[u8], start: usize) -> usize {
    text.get(start..)
        .map(|t| {
            t.iter()
                .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
                .count()
        })
        .unwrap_or(0)
        .max(1)
}

fn include_span(text: &[u8], from: usize) -> Option<(usize, usize)> {
    let line_end = text[from.min(text.len())..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(text.len(), |p| from + p);
    let line = &text[from..line_end];
    let open = line.iter().position(|&b| b == b'"' || b == b'<')?;
    let close_ch = if line[open] == b'"' { b'"' } else { b'>' };
    let close = line[open + 1..].iter().position(|&b| b == close_ch)? + open + 1;
    Some((from + open + 1, close - open - 1))
}
