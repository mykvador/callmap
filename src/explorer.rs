//! What happens when callmap.exe is opened from Explorer rather than from a
//! terminal: there are no arguments to read, and the console window closes
//! the moment the program exits, taking any message with it.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode};

unsafe extern "system" {
    fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
}

/// True when this process is alone in its console, which is the case when
/// Explorer made the console for it, and not when a shell already had one.
pub fn own_console() -> bool {
    let mut ids = [0u32; 2];
    unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) == 1 }
}

pub fn run() -> ExitCode {
    println!("callmap shows a C project as a map of who calls what.");
    println!("Pick the project's folder in the window that opens.");
    let Some(root) = pick_folder().or_else(type_folder) else {
        return pause(ExitCode::SUCCESS);
    };
    println!(
        "Indexing {}. The first time takes a while on a big project.",
        root.display()
    );
    let args = crate::OpenArgs {
        index: crate::IndexArgs {
            root,
            compdb: None,
            jobs: None,
            verbose: false,
        },
        host: "127.0.0.1".into(),
        port: 7461,
        no_browser: false,
        watch: false,
    };
    match crate::open(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            println!("callmap: {e}");
            pause(ExitCode::FAILURE)
        }
    }
}

/// The standard folder picker, shown through PowerShell so callmap does not
/// have to carry a GUI toolkit for one dialog.
fn pick_folder() -> Option<PathBuf> {
    const SCRIPT: &str = "
        Add-Type -AssemblyName System.Windows.Forms
        [Console]::OutputEncoding = [Text.Encoding]::UTF8
        $owner = New-Object System.Windows.Forms.Form -Property @{ TopMost = $true }
        $dialog = New-Object System.Windows.Forms.FolderBrowserDialog
        $dialog.Description = 'Folder of a C project'
        $dialog.ShowNewFolderButton = $false
        if ($dialog.ShowDialog($owner) -eq 'OK') { $dialog.SelectedPath }
    ";
    let out = Command::new("powershell")
        .args(["-NoProfile", "-STA", "-Command", SCRIPT])
        .output()
        .ok()?;
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// When the dialog cannot be shown or is closed, a path can still be pasted.
fn type_folder() -> Option<PathBuf> {
    loop {
        print!("Paste the folder's path and press Enter, or just press Enter to quit: ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim().trim_matches('"');
        if line.is_empty() {
            return None;
        }
        let path = PathBuf::from(line);
        if path.is_dir() {
            return Some(path);
        }
        println!("{line} is not a folder.");
    }
}

fn pause(code: ExitCode) -> ExitCode {
    print!("Press Enter to close this window.");
    let _ = std::io::stdout().flush();
    let _ = std::io::stdin().lock().read_line(&mut String::new());
    code
}
