mod clang;
mod compdb;
mod db;
mod extract;
mod indexer;
mod model;
mod query;
mod search;
mod server;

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
    /// Build or refresh the index for a project
    Index(IndexArgs),
    /// Serve the map of an indexed project and open it in a browser
    Open(OpenArgs),
}

#[derive(clap::Args)]
struct OpenArgs {
    /// Project root
    #[arg(default_value = ".")]
    root: PathBuf,
    /// Address to listen on; use 0.0.0.0 to reach it from another machine
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    #[arg(long, default_value_t = 7461)]
    port: u16,
    /// Only print the address
    #[arg(long)]
    no_browser: bool,
}

#[derive(clap::Args)]
struct IndexArgs {
    /// Project root
    #[arg(default_value = ".")]
    root: PathBuf,
    /// compile_commands.json to use instead of looking for one
    #[arg(short = 'p', long)]
    compdb: Option<PathBuf>,
    /// Parallel parsers
    #[arg(short, long)]
    jobs: Option<usize>,
    /// Print every file as it is indexed
    #[arg(short, long)]
    verbose: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Index(args) => index(args),
        Command::Open(args) => open(args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("callmap: {e}");
            ExitCode::FAILURE
        }
    }
}

fn index(args: IndexArgs) -> Result<(), String> {
    let root = args
        .root
        .canonicalize()
        .map_err(|e| format!("{}: {e}", args.root.display()))?;
    let units = match args.compdb.or_else(|| compdb::find(&root)) {
        Some(path) => compdb::load(&path).map_err(|e| format!("{}: {e}", path.display()))?,
        None => {
            eprintln!("no compile_commands.json found, guessing include paths");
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
        jobs,
        verbose: args.verbose,
    };
    let s = indexer::run(units, &opts)?;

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
    Ok(())
}

fn open(args: OpenArgs) -> Result<(), String> {
    let root = args
        .root
        .canonicalize()
        .map_err(|e| format!("{}: {e}", args.root.display()))?;
    let db = root.join(".callmap/index.db");
    if !db.is_file() {
        return Err(format!(
            "{} is not indexed yet; run `callmap index {}` first",
            root.display(),
            args.root.display()
        ));
    }
    let app = server::App::load(root, db)?;
    let (server, addr) = server::bind(&args.host, args.port)?;
    let url = format!("http://{addr}/");
    eprintln!("{} symbols, serving on {url}", app.symbol_count());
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
