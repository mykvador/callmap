use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::{Args, ValueEnum};

use super::{Database, canonical};

#[derive(Clone, Copy, ValueEnum)]
enum System {
    Cmake,
    Make,
    Kernel,
}

#[derive(Args)]
pub struct Generate {
    #[arg(default_value = ".", help = "Project root")]
    root: PathBuf,
    #[arg(long, value_enum, help = "Override build system detection")]
    system: Option<System>,
    #[arg(long, help = "CMake output directory (default: build)")]
    build_dir: Option<PathBuf>,
    #[arg(long, help = "Check one CMake target and its dependencies")]
    target: Option<String>,
    #[arg(long, help = "Execute the build commands in a trusted project")]
    run: bool,
    #[arg(last = true, help = "Arguments for cmake or make")]
    args: Vec<String>,
}

struct Plan {
    cmake: bool,
    commands: Vec<Command>,
    database: PathBuf,
}

fn detect(root: &Path) -> Result<System, String> {
    if root
        .join("scripts/clang-tools/gen_compile_commands.py")
        .is_file()
        && root.join("Kbuild").is_file()
    {
        Ok(System::Kernel)
    } else if root.join("CMakeLists.txt").is_file() {
        Ok(System::Cmake)
    } else if ["GNUmakefile", "makefile", "Makefile"]
        .iter()
        .any(|f| root.join(f).is_file())
    {
        Ok(System::Make)
    } else {
        Err("no CMakeLists.txt or Makefile found. Use --system to select a build system".into())
    }
}

fn display_arg(arg: &OsStr) -> String {
    let value = arg.to_string_lossy();
    if value.is_empty()
        || value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '&' | '|' | '$'))
    {
        format!(
            "\"{}\"",
            value
                .replace('"', "\\\"")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
        )
    } else {
        value.into_owned()
    }
}

impl Generate {
    fn plan(&self, root: &Path) -> Result<Plan, String> {
        let system = self.system.map_or_else(|| detect(root), Ok)?;
        if self.build_dir.is_some() && !matches!(system, System::Cmake) {
            return Err("--build-dir is only valid for CMake".into());
        }
        if self.target.is_some() && !matches!(system, System::Cmake) {
            return Err("--target requires CMake".into());
        }
        let mut commands = Vec::new();
        let dir = match system {
            System::Cmake => {
                let dir = self.build_dir.as_deref().unwrap_or(Path::new("build"));
                let mut cmd = Command::new("cmake");
                cmd.args(["-S", ".", "-B"]).arg(dir);
                if cfg!(windows)
                    && !root.join(dir).join("CMakeCache.txt").is_file()
                    && std::env::var_os("CMAKE_GENERATOR").is_none()
                    && !self.args.iter().any(|a| a.starts_with("-G"))
                {
                    cmd.args(["-G", "Ninja"]);
                }
                cmd.args(&self.args)
                    .arg("-DCMAKE_EXPORT_COMPILE_COMMANDS=ON");
                commands.push(cmd);
                root.join(dir)
            }
            System::Make => {
                let mut cmd = Command::new("bear");
                cmd.args(["--", "make", "-B"]).args(&self.args);
                commands.push(cmd);
                root.to_owned()
            }
            System::Kernel => {
                let setting = |key: &str, env: &str| {
                    self.args
                        .iter()
                        .rev()
                        .find_map(|v| v.strip_prefix(key))
                        .map(PathBuf::from)
                        .or_else(|| std::env::var_os(env).map(PathBuf::from))
                };
                let dir = root.join(setting("O=", "KBUILD_OUTPUT").unwrap_or_default());
                let config = setting("KCONFIG_CONFIG=", "KCONFIG_CONFIG")
                    .unwrap_or_else(|| PathBuf::from(".config"));
                let mut make = |target: &str| {
                    let mut cmd = Command::new("make");
                    cmd.args(&self.args).arg(target);
                    commands.push(cmd);
                };
                if !dir.join(config).is_file() {
                    make("defconfig");
                }
                make("all");
                make("compile_commands.json");
                dir
            }
        };
        Ok(Plan {
            cmake: matches!(system, System::Cmake),
            commands,
            database: dir.join("compile_commands.json"),
        })
    }

    pub fn prepare(&self) -> Result<(), String> {
        let root = canonical(&self.root).map_err(|e| format!("{}: {e}", self.root.display()))?;
        let Plan {
            cmake,
            mut commands,
            database,
        } = self.plan(&root)?;
        println!("Project: {}", root.display());
        if let Some(target) = &self.target {
            println!("CMake target: {target}");
        }
        if cmake && self.run {
            super::cmake::request(database.parent().unwrap())
                .map_err(|e| format!("cannot request CMake target information: {e}"))?;
        }
        for cmd in &mut commands {
            let program = display_arg(cmd.get_program());
            let args = cmd
                .get_args()
                .map(display_arg)
                .collect::<Vec<_>>()
                .join(" ");
            println!("{program} {args}");
            if self.run {
                let status = cmd
                    .current_dir(&root)
                    .status()
                    .map_err(|e| format!("could not start {program}: {e}"))?;
                if !status.success() {
                    return Err(format!("{program} failed ({status})"));
                }
            }
        }
        println!("Database: {}", database.display());
        if !self.run {
            println!(
                "Preview only. Add --run before -- to execute these commands in a trusted project."
            );
            return Ok(());
        }
        let units = Database::read(&database)
            .and_then(|db| db.select(self.target.as_deref())?.units())
            .map_err(|e| format!("{}: {e}", database.display()))?;
        if units.is_empty() {
            return Err(format!("no C files in {}", database.display()));
        }
        let count = units.len();
        let files = if count == 1 { "file" } else { "files" };
        println!("{count} C {files}");
        let project = display_arg(self.root.as_os_str());
        let path = display_arg(database.as_os_str());
        let target = self.target.as_deref().map_or_else(String::new, |name| {
            format!(" --target {}", display_arg(OsStr::new(name)))
        });
        println!("callmap open {project} -p {path}{target}");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generate(system: System, args: &[&str]) -> Generate {
        Generate {
            root: PathBuf::new(),
            system: Some(system),
            build_dir: None,
            target: None,
            run: false,
            args: args.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn make_captures_rebuilds_and_keeps_arguments_intact() {
        let input = generate(System::Make, &["-j2", "CFLAGS=-g -O1"]);
        let plan = input.plan(&input.root).unwrap();
        assert_eq!(plan.commands[0].get_program(), "bear");
        assert!(
            plan.commands[0]
                .get_args()
                .eq(["--", "make", "-B", "-j2", "CFLAGS=-g -O1"])
        );
    }

    #[test]
    fn cmake_uses_the_requested_output_directory_and_generator() {
        let mut input = generate(System::Cmake, &["-G", "Unix Makefiles"]);
        input.build_dir = Some(PathBuf::from("build dir"));
        let plan = input.plan(&input.root).unwrap();
        assert_eq!(plan.database, Path::new("build dir/compile_commands.json"));
        assert!(plan.commands[0].get_args().eq([
            "-S",
            ".",
            "-B",
            "build dir",
            "-G",
            "Unix Makefiles",
            "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON"
        ]));
    }

    #[test]
    fn kbuild_keeps_an_existing_configuration_and_builds_out_of_tree() {
        let input = generate(System::Kernel, &["O=out", "LLVM=1"]);
        let plan = input.plan(&input.root).unwrap();
        assert_eq!(plan.database, Path::new("out/compile_commands.json"));
        assert!(
            plan.commands[0]
                .get_args()
                .eq(["O=out", "LLVM=1", "defconfig"])
        );
        let input = generate(System::Kernel, &["KCONFIG_CONFIG=Cargo.toml", "LLVM=1"]);
        let plan = input.plan(&input.root).unwrap();
        assert_eq!(plan.commands.len(), 2);
        assert!(
            plan.commands[0]
                .get_args()
                .eq(["KCONFIG_CONFIG=Cargo.toml", "LLVM=1", "all"])
        );
        assert!(plan.commands[1].get_args().eq([
            "KCONFIG_CONFIG=Cargo.toml",
            "LLVM=1",
            "compile_commands.json"
        ]));
    }
}
