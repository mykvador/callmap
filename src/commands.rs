use std::io::{self, Write};
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde::Serialize;

use crate::model::{Kind, role};
use crate::query::{Access, Item, Query};
use crate::{compdb, db, search::Names};

#[derive(Args)]
pub struct Input {
    #[arg(default_value = ".", help = "Project with an existing .callmap index")]
    root: PathBuf,
    #[arg(long, help = "Emit machine-readable JSON")]
    json: bool,
}

#[derive(Subcommand)]
pub enum Request {
    #[command(about = "Show compiler errors and index coverage")]
    Doctor {
        #[command(flatten)]
        input: Input,
        #[arg(long, default_value = "")]
        filter: String,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    #[command(about = "Find symbols by name or by type.member")]
    Search {
        query: String,
        #[command(flatten)]
        input: Input,
        #[arg(long)]
        kind: Option<Kind>,
        #[arg(long, default_value_t = 40)]
        limit: usize,
    },
    #[command(about = "Show calls, uses and members of a symbol")]
    Inspect {
        symbol: String,
        #[command(flatten)]
        input: Input,
    },
    #[command(about = "Trace a path to a function, field or global")]
    Path {
        from: String,
        to: String,
        #[command(flatten)]
        input: Input,
        #[arg(long, help = "Consider possible calls through pointers")]
        indirect: bool,
        #[arg(
            long,
            value_enum,
            default_value = "any",
            help = "Filter accesses to a field or global"
        )]
        access: Access,
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=5), help = "Number of alternative routes including the shortest")]
        limit: u8,
        #[arg(long, help = "Omit a function from the search (repeatable)")]
        avoid: Vec<String>,
    },
    #[command(about = "List users of a function, field or global and their callers")]
    Impact {
        symbol: String,
        #[command(flatten)]
        input: Input,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=12))]
        depth: u8,
        #[arg(long)]
        indirect: bool,
        #[arg(
            long,
            value_enum,
            default_value = "any",
            help = "Filter accesses to a field or global"
        )]
        access: Access,
        #[arg(long, default_value = "")]
        filter: String,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
}

fn access(roles: u16) -> String {
    let mut names = Vec::new();
    for (bit, label) in [
        (role::READ, "read"),
        (role::WRITE, "write"),
        (role::ADDR, "address"),
    ] {
        if roles & bit != 0 {
            names.push(label);
        }
    }
    names.join("+")
}

fn rows(out: &mut impl Write, items: &[Item], indent: &str) -> io::Result<()> {
    for item in items {
        let s = &item.sym;
        let via = item
            .via
            .as_ref()
            .map(|v| format!(" via {}", v.qualified()))
            .unwrap_or_default();
        let how = access(item.roles);
        write!(
            out,
            "{indent}#{}  {}{via}  {}",
            s.id,
            s.qualified(),
            s.location()
        )?;
        if !how.is_empty() {
            write!(out, "  {how}")?;
        }
        writeln!(out)?;
        rows(out, &item.children, "    ")?;
        if item.more > 0 {
            writeln!(out, "    +{} more", item.more)?;
        }
    }
    Ok(())
}

fn json(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    writeln!(out)
}

impl Request {
    pub fn run(self) -> Result<(), String> {
        let input = match &self {
            Self::Doctor { input, .. }
            | Self::Search { input, .. }
            | Self::Inspect { input, .. }
            | Self::Path { input, .. }
            | Self::Impact { input, .. } => input,
        };
        let root =
            compdb::canonical(&input.root).map_err(|e| format!("{}: {e}", input.root.display()))?;
        let mut conn = db::open_index(&root)?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let q = Query::new(&tx, &root);
        let mut out = io::BufWriter::new(io::stdout().lock());
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            if !input.json && !matches!(self, Self::Doctor { .. }) {
                let broken: i64 =
                    tx.query_row("SELECT count(*) FROM units WHERE errors>0", [], |r| {
                        r.get(0)
                    })?;
                if broken > 0 {
                    eprintln!("warning: {broken} units have errors. See callmap doctor");
                }
            }
            match &self {
                Self::Doctor { filter, limit, .. } => {
                    let r = q.diagnostics(filter, 0, *limit)?;
                    if input.json {
                        json(&mut out, &r)?;
                        return Ok(());
                    }
                    writeln!(out, "{}", r.clang)?;
                    writeln!(
                        out,
                        "Commands: {}",
                        r.compdb.as_deref().unwrap_or("guessed include paths")
                    )?;
                    writeln!(
                        out,
                        "{} of {} units without errors, {} failed to parse, {} errors",
                        r.units - r.broken,
                        r.units,
                        r.failed,
                        r.errors
                    )?;
                    for p in &r.problems {
                        let line = p.line.map(|l| format!(":{l}")).unwrap_or_default();
                        write!(out, "{}{}: {}", p.path, line, p.message)?;
                        if p.path != p.unit {
                            write!(out, " (in {})", p.unit)?;
                        }
                        writeln!(out)?;
                    }
                    if r.matches > r.problems.len() {
                        writeln!(
                            out,
                            "+{} more, use --filter or --limit",
                            r.matches - r.problems.len()
                        )?;
                    }
                }
                Self::Search {
                    query, kind, limit, ..
                } => {
                    let names = Names::load(&tx, &root)?;
                    let hits = names.search(query, *limit, kind.as_slice());
                    if input.json {
                        json(&mut out, &hits)?;
                        return Ok(());
                    }
                    for h in hits {
                        let prefix = h.parent.map(|p| format!("{p}.")).unwrap_or_default();
                        let location = h.path.unwrap_or("external");
                        let line = h.line.map(|n| format!(":{n}")).unwrap_or_default();
                        writeln!(
                            out,
                            "#{}  {prefix}{}  {:?}  {location}{line}",
                            h.id, h.name, h.kind
                        )?;
                    }
                }
                Self::Inspect { symbol, .. } => {
                    let s = q.select(symbol, &[])?;
                    let n = q.neighborhood(s.id)?.ok_or("symbol unavailable")?;
                    if input.json {
                        json(&mut out, &n)?;
                        return Ok(());
                    }
                    writeln!(
                        out,
                        "#{}  {}  {:?}  {}",
                        s.id,
                        s.qualified(),
                        s.kind,
                        s.location()
                    )?;
                    if !s.ty.is_empty() {
                        writeln!(out, "{}", s.ty)?;
                    }
                    if !n.members.is_empty() {
                        writeln!(out, "Members")?;
                        rows(&mut out, &n.members, "  ")?;
                    }
                    for g in n.incoming.iter().chain(&n.outgoing) {
                        writeln!(out, "{}", g.title)?;
                        rows(&mut out, &g.items, "  ")?;
                        if g.more > 0 {
                            writeln!(out, "  +{} more", g.more)?;
                        }
                    }
                }
                Self::Path {
                    from,
                    to,
                    indirect,
                    access: mode,
                    limit,
                    avoid,
                    ..
                } => {
                    let function = |s: &str| q.select(s, &[Kind::Function]).map(|s| s.id);
                    let omitted = avoid
                        .iter()
                        .map(|s| function(s))
                        .collect::<Result<Vec<_>, _>>()?;
                    let r = q
                        .paths(
                            function(from)?,
                            q.select(to, &[Kind::Function, Kind::Field, Kind::Global])?
                                .id,
                            *indirect,
                            *limit as usize,
                            &omitted,
                            *mode,
                        )?
                        .ok_or("invalid endpoints")?;
                    if input.json {
                        json(&mut out, &r)?;
                        return Ok(());
                    }
                    if r.routes.is_empty() {
                        writeln!(out, "No path found in this index")?;
                    }
                    for (index, path) in r.routes.iter().enumerate() {
                        let unit = if path.iter().any(|hop| hop.access.is_some()) {
                            "step"
                        } else {
                            "call"
                        };
                        let count = path.len() - 1;
                        let suffix = if count == 1 { "" } else { "s" };
                        writeln!(out, "Route {} ({count} {unit}{suffix})", index + 1)?;
                        for hop in path {
                            let file = hop.path.as_deref().unwrap_or("external");
                            let line = hop.line.map(|n| format!(":{n}")).unwrap_or_default();
                            write!(out, "  {}  {file}{line}", hop.sym.qualified())?;
                            if let Some(roles) = hop.access {
                                write!(out, "  {}", access(roles))?;
                            }
                            if let Some(slot) = &hop.via {
                                write!(out, "  possible via ")?;
                                if let Some(table) = &hop.receiver {
                                    write!(out, "{}", table.qualified())?;
                                    if let Some(index) = hop.element {
                                        write!(out, "[{index}]")?;
                                    }
                                    if table.id != slot.id {
                                        write!(out, ".{}", slot.name)?;
                                    }
                                } else {
                                    write!(out, "{}", slot.qualified())?;
                                }
                            }
                            writeln!(out)?;
                            for proof in &hop.evidence {
                                writeln!(
                                    out,
                                    "    {} <- {} at {}:{}",
                                    proof.slot.qualified(),
                                    proof.value.qualified(),
                                    proof.path,
                                    proof.line
                                )?;
                            }
                        }
                    }
                    if r.limited {
                        writeln!(out, "Path search limit reached")?;
                    }
                }
                Self::Impact {
                    symbol,
                    depth,
                    indirect,
                    access: mode,
                    filter,
                    offset,
                    ..
                } => {
                    let s = q.select(symbol, &[Kind::Function, Kind::Field, Kind::Global])?;
                    let r = q
                        .impact(s.id, *depth as usize, *indirect, filter, *offset, *mode)?
                        .ok_or("impact unavailable")?;
                    if input.json {
                        json(&mut out, &r)?;
                        return Ok(());
                    }
                    writeln!(
                        out,
                        "{}: {} direct, {} total, {} files, {} via pointers",
                        s.qualified(),
                        r.immediate,
                        r.total,
                        r.files,
                        r.possible
                    )?;
                    for row in &r.rows {
                        let via = if row.possible { " possible" } else { "" };
                        writeln!(
                            out,
                            "  {}  {}  {}{via}  {}",
                            row.depth,
                            row.sym.qualified(),
                            row.sym.location(),
                            access(row.roles)
                        )?;
                    }
                    if *offset + r.rows.len() < r.matches {
                        writeln!(out, "More results with --offset {}", *offset + r.rows.len())?;
                    }
                    if r.limited {
                        writeln!(out, "Impact search limit reached")?;
                    }
                }
            }
            Ok(())
        })();
        result.map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())
    }
}
