use std::error::Error;
use std::io::{self, Write};
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde::Serialize;

use crate::model::Kind;
use crate::query::{Access, PathOptions, Query};
use crate::{compdb, db, search::Names};

mod output;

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
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=PathOptions::MAX_ROUTES as i64), help = "Number of alternative routes including the shortest")]
        limit: u8,
        #[arg(long, help = "Omit a function from the search (repeatable)")]
        avoid: Vec<String>,
        #[arg(
            long,
            help = "Visit a function along the way (up to 8, or 126 with --exact)"
        )]
        via: Vec<String>,
        #[arg(
            long,
            conflicts_with_all = ["avoid", "access", "limit"],
            help = "Require adjacent calls in the supplied function sequence"
        )]
        exact: bool,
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

impl Request {
    pub fn run(self) -> Result<(), String> {
        let mut out = io::BufWriter::new(io::stdout().lock());
        self.execute(&mut out).map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())
    }

    fn execute(&self, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
        let input = match self {
            Self::Doctor { input, .. }
            | Self::Search { input, .. }
            | Self::Inspect { input, .. }
            | Self::Path { input, .. }
            | Self::Impact { input, .. } => input,
        };
        let root =
            compdb::canonical(&input.root).map_err(|e| format!("{}: {e}", input.root.display()))?;
        let mut conn = db::open_index(&root)?;
        let tx = conn.transaction()?;
        let q = Query::new(&tx, &root);
        if !input.json && !matches!(self, Self::Doctor { .. }) {
            let broken: i64 =
                tx.query_row("SELECT count(*) FROM units WHERE errors>0", [], |r| {
                    r.get(0)
                })?;
            if broken > 0 {
                eprintln!("warning: {broken} units have errors. See callmap doctor");
            }
        }

        let target = |name: &str, mode: Access| {
            let sym = q.select(name, &[Kind::Function, Kind::Field, Kind::Global])?;
            if sym.kind == Kind::Function && mode != Access::Any {
                return Err("--access requires a field or global".to_string());
            }
            Ok(sym.id)
        };
        match self {
            Self::Doctor { filter, limit, .. } => {
                let report = q.diagnostics(filter, 0, *limit)?;
                input.print(out, &report, output::doctor)?;
            }
            Self::Search {
                query, kind, limit, ..
            } => {
                let names = Names::load(&tx, &root)?;
                let hits = names.search(query, *limit, kind.as_slice());
                input.print(out, hits.as_slice(), output::search)?;
            }
            Self::Inspect { symbol, .. } => {
                let sym = q.select(symbol, &[])?;
                let info = q.neighborhood(sym.id)?.ok_or("symbol unavailable")?;
                input.print(out, &info, output::inspect)?;
            }
            Self::Path {
                from,
                to,
                indirect,
                access,
                limit,
                avoid,
                via,
                exact,
                ..
            } => {
                let function = |s: &str| q.select(s, &[Kind::Function]).map(|s| s.id);
                let max = PathOptions::max_via(*exact);
                if via.len() > max {
                    return Err(format!("use up to {max} intermediate functions").into());
                }
                let functions = |items: &[String]| {
                    items
                        .iter()
                        .map(|s| function(s))
                        .collect::<Result<Vec<_>, _>>()
                };
                let required = functions(via)?;
                let omitted = functions(avoid)?;
                if required.iter().any(|id| omitted.contains(id)) {
                    return Err("a required function cannot also be excluded".into());
                }
                let routes = q
                    .paths(
                        function(from)?,
                        if *exact {
                            function(to)?
                        } else {
                            target(to, *access)?
                        },
                        PathOptions {
                            exact: *exact,
                            indirect: *indirect,
                            limit: *limit as usize,
                            avoid: omitted,
                            via: required,
                            access: *access,
                        },
                    )?
                    .ok_or("invalid endpoints")?;
                input.print(out, &routes, output::routes)?;
            }
            Self::Impact {
                symbol,
                depth,
                indirect,
                access,
                filter,
                offset,
                ..
            } => {
                let report = q
                    .impact(
                        target(symbol, *access)?,
                        *depth as usize,
                        *indirect,
                        filter,
                        *offset,
                        *access,
                    )?
                    .ok_or("impact unavailable")?;
                input.print(out, &report, |out, value| {
                    output::impact(out, value, *offset)
                })?;
            }
        }
        Ok(())
    }
}

impl Input {
    fn print<T: Serialize + ?Sized, W: Write>(
        &self,
        out: &mut W,
        value: &T,
        text: impl FnOnce(&mut W, &T) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.json {
            serde_json::to_writer(&mut *out, value)?;
            writeln!(out)
        } else {
            text(out, value)
        }
    }
}
