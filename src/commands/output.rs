use std::io::{self, Write};

use crate::model::role;
use crate::query::{Assignment, Hop, Impact, Item, Neighborhood, Report, Routes, Sym};
use crate::search::Hit;

fn access(roles: u16) -> String {
    let mut names = Vec::new();
    for (bit, label) in [
        (role::CALL, "call"),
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

pub fn doctor(out: &mut impl Write, r: &Report) -> io::Result<()> {
    writeln!(out, "{}", r.clang)?;
    writeln!(
        out,
        "Commands: {}",
        r.compdb.as_deref().unwrap_or("guessed include paths")
    )?;
    writeln!(
        out,
        "Units without errors: {}/{}. Failed to parse: {}. Errors: {}",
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
    Ok(())
}

pub fn search(out: &mut impl Write, hits: &[Hit<'_>]) -> io::Result<()> {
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
    Ok(())
}

pub fn inspect(out: &mut impl Write, n: &Neighborhood) -> io::Result<()> {
    let s = &n.symbol;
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
        rows(out, &n.members, "  ")?;
    }
    for g in n.incoming.iter().chain(&n.outgoing) {
        writeln!(out, "{}", g.title)?;
        rows(out, &g.items, "  ")?;
        if g.more > 0 {
            writeln!(out, "  +{} more", g.more)?;
        }
    }
    Ok(())
}

pub fn routes(out: &mut impl Write, r: &Routes) -> io::Result<()> {
    if let Some(gap) = &r.mismatch {
        writeln!(
            out,
            "No matching call at step {} ({} -> {}) for this sequence",
            gap.at + 1,
            gap.from,
            gap.to
        )?;
    } else if r.routes.is_empty() {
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
            step(out, hop)?;
        }
    }
    if r.limited {
        writeln!(out, "Path search limit reached")?;
    }
    Ok(())
}

fn assignments(out: &mut impl Write, evidence: &[Assignment], indent: &str) -> io::Result<()> {
    for proof in evidence {
        writeln!(
            out,
            "{indent}{} <- {} at {}:{}",
            proof.slot.qualified(),
            proof.value.qualified(),
            proof.path,
            proof.line
        )?;
    }
    Ok(())
}

fn via(
    out: &mut impl Write,
    slot: &Sym,
    receiver: Option<&Sym>,
    element: Option<u32>,
) -> io::Result<()> {
    if let Some(table) = receiver {
        write!(out, "{}", table.qualified())?;
        if let Some(index) = element {
            write!(out, "[{index}]")?;
        }
        if table.id != slot.id {
            write!(out, ".{}", slot.name)?;
        }
    } else {
        write!(out, "{}", slot.qualified())?;
    }
    Ok(())
}

fn step(out: &mut impl Write, hop: &Hop) -> io::Result<()> {
    let file = hop.path.as_deref().unwrap_or("external");
    let line = hop.line.map(|n| format!(":{n}")).unwrap_or_default();
    write!(out, "  {}  {file}{line}", hop.sym.qualified())?;
    if let Some(roles) = hop.access {
        write!(out, "  {}", access(roles))?;
    }
    if let Some(slot) = &hop.via {
        write!(out, "  possible via ")?;
        via(out, slot, hop.receiver.as_ref(), hop.element)?;
    }
    writeln!(out)?;
    assignments(out, &hop.evidence, "    ")?;
    for option in &hop.bindings {
        write!(out, "    alternative at {}:{}", option.path, option.line)?;
        if let Some(slot) = &option.via {
            write!(out, " via ")?;
            via(out, slot, option.receiver.as_ref(), option.element)?;
        }
        writeln!(out)?;
        assignments(out, &option.evidence, "      ")?;
    }
    if hop.more_bindings {
        writeln!(out, "    additional call sites omitted")?;
    }
    Ok(())
}

pub fn impact(out: &mut impl Write, r: &Impact, offset: usize) -> io::Result<()> {
    writeln!(
        out,
        "{}: {} immediate, {} total, {} {}, {} via pointers",
        r.symbol.qualified(),
        r.immediate,
        r.total,
        r.files,
        if r.files == 1 { "file" } else { "files" },
        r.possible
    )?;
    for row in &r.rows {
        let via = if row.possible { " possible" } else { "" };
        let roles = access(row.roles);
        let gap = if roles.is_empty() { "" } else { "  " };
        writeln!(
            out,
            "  {}  {}  {}{via}{gap}{roles}",
            row.depth,
            row.sym.qualified(),
            row.site
                .and_then(|site| row
                    .sym
                    .path
                    .as_ref()
                    .map(|path| format!("{path}:{}", site.line)))
                .unwrap_or_else(|| row.sym.location())
        )?;
    }
    if offset.saturating_add(r.rows.len()) < r.matches {
        writeln!(
            out,
            "More results with --offset {}",
            offset.saturating_add(r.rows.len())
        )?;
    }
    if r.limited {
        writeln!(out, "Impact search limit reached")?;
    }
    Ok(())
}
