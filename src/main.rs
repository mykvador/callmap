mod clang;
mod commands;
mod compdb;
mod db;
#[cfg(windows)]
mod explorer;
mod extract;
mod indexer;
mod model;
mod query;
mod search;
mod server;
mod watch;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Read unfamiliar C code as a clickable call map")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Build or refresh the index for a project")]
    Index {
        #[command(flatten)]
        args: IndexArgs,
        #[arg(long, help = "Emit indexing statistics as JSON")]
        json: bool,
    },
    #[command(about = "Refresh the index, then serve the map and open it in a browser")]
    Open(OpenArgs),
    #[command(about = "Prepare compile_commands.json with CMake, Make or Linux Kbuild")]
    Compdb(compdb::Generate),
    #[command(flatten)]
    Read(commands::Request),
}

#[derive(clap::Args)]
struct OpenArgs {
    #[command(flatten)]
    index: IndexArgs,
    #[arg(
        long,
        default_value = "127.0.0.1",
        help = "Listen address (loopback by default)"
    )]
    host: String,
    #[arg(long, default_value_t = 7461)]
    port: u16,
    #[arg(long, help = "Only print the address")]
    no_browser: bool,
    #[arg(long, help = "Re-index saved files and refresh the browser")]
    watch: bool,
}

#[derive(clap::Args)]
struct IndexArgs {
    #[arg(default_value = ".", help = "Project root")]
    root: PathBuf,
    #[arg(
        short = 'p',
        long,
        help = "compile_commands.json to use instead of looking for one"
    )]
    compdb: Option<PathBuf>,
    #[arg(short, long, help = "Parallel parsers")]
    jobs: Option<usize>,
    #[arg(short, long, help = "Print every file as it is indexed")]
    verbose: bool,
}

fn main() -> ExitCode {
    #[cfg(windows)]
    if std::env::args_os().len() == 1 && explorer::own_console() {
        return explorer::run();
    }
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Index { args, json } => index(&args, json).map(|_| ()),
        Command::Open(args) => open(args),
        Command::Compdb(args) => args.prepare(),
        Command::Read(request) => request.run(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("callmap: {e}");
            ExitCode::FAILURE
        }
    }
}

fn index(args: &IndexArgs, json: bool) -> Result<Option<indexer::Changes>, String> {
    let root =
        compdb::canonical(&args.root).map_err(|e| format!("{}: {e}", args.root.display()))?;
    let compdb = args.compdb.clone().or_else(|| compdb::find(&root));
    let units = match &compdb {
        Some(path) => compdb::load(path).map_err(|e| format!("{}: {e}", path.display()))?,
        None => {
            eprintln!(
                "no compile_commands.json found, guessing include paths. Try callmap compdb to see build options"
            );
            compdb::guess(&root)
        }
    };
    if units.is_empty() {
        return Err("nothing to index: no .c files".into());
    }
    let dir = root.join(".callmap");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let jobs = args
        .jobs
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    let opts = indexer::Options {
        root,
        db: dir.join("index.db"),
        compdb,
        jobs,
        verbose: args.verbose,
    };
    let s = indexer::run(units, &opts)?;
    if json {
        let report = serde_json::json!({
            "units":s.units, "parsed":s.reindexed, "symbols":s.symbols,
            "references":s.occurrences, "edges":s.edges,
            "changed":s.changes.is_some(), "seconds":s.elapsed.as_secs_f64(),"timings":s.timings,
            "failed":s.failed,"broken":s.with_errors
        });
        println!("{report}");
        return Ok(s.changes);
    }

    eprintln!(
        "{} units ({} parsed) in {:.1}s: {} symbols, {} references, {} edges",
        s.units,
        s.reindexed,
        s.elapsed.as_secs_f64(),
        s.symbols,
        s.occurrences,
        s.edges
    );
    if s.with_errors > 0 {
        eprintln!(
            "{} units had compile errors; their index may be incomplete",
            s.with_errors
        );
    }
    for (path, why) in &s.failed {
        eprintln!("failed: {}: {why}", path.display());
    }
    Ok(s.changes)
}

fn open(args: OpenArgs) -> Result<(), String> {
    index(&args.index, false)?;
    let root = compdb::canonical(&args.index.root)
        .map_err(|e| format!("{}: {e}", args.index.root.display()))?;
    let db = root.join(".callmap/index.db");
    let mut app = server::App::load(root, db)?;
    if args.watch {
        watch::start(&mut app, args.index)?;
    }
    let (server, addr) = server::bind(&args.host, args.port)?;
    let url = format!("http://{addr}/");
    eprintln!("serving on {url}, press Ctrl+C to stop");
    if !args.no_browser {
        launch_browser(&url);
    }
    server::serve(server, app, 4);
    Ok(())
}

fn launch_browser(url: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}
