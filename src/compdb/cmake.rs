use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Error, ErrorKind};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use super::{Entry, absolute, is_c_source};

const API: &str = ".cmake/api/v1";

pub(super) fn request(build: &Path) -> io::Result<()> {
    let query = build.join(API).join("query/client-callmap");
    fs::create_dir_all(&query)?;
    match fs::File::create_new(query.join("codemodel-v2")) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

#[derive(Hash)]
pub(super) struct Selection {
    index: PathBuf,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    id: String,
    name: String,
    json_file: String,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, message.into())
}

fn read(path: &Path) -> io::Result<Value> {
    let data = fs::read(path)?;
    serde_json::from_slice(&data).map_err(|e| invalid(format!("{}: {e}", path.display())))
}

fn reply(dir: &Path, file: &str) -> io::Result<Value> {
    if Path::new(file).file_name() != Some(file.as_ref()) || !file.ends_with(".json") {
        return Err(invalid("invalid CMake reply file name"));
    }
    read(&dir.join(file))
}

impl Selection {
    pub(super) fn new(database: &Path, name: &str) -> io::Result<Self> {
        let dir = database.with_file_name(API).join("reply");
        let missing =
            || invalid("CMake target data missing. Run callmap compdb --run in the project first");
        let index = fs::read_dir(dir)
            .map_err(|_| missing())?
            .filter_map(Result::ok)
            .filter(|e| {
                let file = e.file_name();
                let name = file.to_string_lossy();
                name.starts_with("index-") && name.ends_with(".json")
            })
            .map(|e| e.path())
            .max()
            .ok_or_else(missing)?;
        Ok(Self {
            index,
            name: name.to_owned(),
        })
    }

    fn sources(&self) -> io::Result<BTreeMap<PathBuf, BTreeSet<String>>> {
        let dir = self.index.parent().unwrap();
        let index = read(&self.index)?;
        let file = index["objects"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["kind"] == "codemodel" && entry["version"]["major"] == 2)
            .and_then(|entry| entry["jsonFile"].as_str())
            .ok_or_else(|| invalid("CMake codemodel v2 is missing. Run callmap compdb --run"))?;
        let model = reply(dir, file)?;
        let root = Path::new(
            model["paths"]["source"]
                .as_str()
                .ok_or_else(|| invalid("CMake source directory missing"))?,
        );
        let Some([config]) = model["configurations"].as_array().map(Vec::as_slice) else {
            return Err(invalid(
                "use a single-configuration CMake build to select a target",
            ));
        };
        let targets: Vec<Target> = serde_json::from_value(config["targets"].clone())
            .map_err(|e| invalid(e.to_string()))?;
        let Some(start) = targets.iter().find(|t| t.name == self.name) else {
            let names = targets
                .iter()
                .take(20)
                .map(|t| t.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(invalid(format!(
                "no CMake target '{}'. Available targets: {names}",
                self.name
            )));
        };
        let by_id: HashMap<_, _> = targets.iter().map(|t| (t.id.as_str(), t)).collect();
        let mut pending = vec![start];
        let mut visited = HashSet::new();
        let mut files = BTreeMap::<PathBuf, BTreeSet<String>>::new();
        while let Some(target) = pending.pop() {
            if !visited.insert(&target.id) {
                continue;
            }
            let data = reply(dir, &target.json_file)?;
            for edge in data["dependencies"].as_array().into_iter().flatten() {
                if let Some(dep) = edge["id"].as_str().and_then(|id| by_id.get(id)) {
                    pending.push(*dep);
                }
            }
            for source in data["sources"].as_array().into_iter().flatten() {
                let Some(path) = source["path"].as_str().map(Path::new) else {
                    continue;
                };
                if source["compileGroupIndex"].is_number() && is_c_source(path) {
                    files
                        .entry(absolute(root, path))
                        .or_default()
                        .insert(target.name.clone());
                }
            }
        }
        Ok(files)
    }

    pub(super) fn filter(&self, base: &Path, entries: Vec<Entry>) -> io::Result<Vec<Entry>> {
        let files = self.sources()?;
        let mut commands = BTreeMap::<PathBuf, Vec<Entry>>::new();
        for entry in entries {
            let file = absolute(&base.join(&entry.directory), &entry.file);
            if files.contains_key(&file) {
                commands.entry(file).or_default().push(entry);
            }
        }
        let mut selected = Vec::new();
        for (path, owners) in files {
            let mut rows = commands.remove(&path).unwrap_or_default();
            if rows.len() > 1 {
                rows.retain(|entry| {
                    let output = entry
                        .output
                        .as_deref()
                        .or(entry.command.as_deref())
                        .unwrap_or("");
                    let output = output.replace('\\', "/");
                    owners
                        .iter()
                        .any(|name| output.contains(&format!("CMakeFiles/{name}.dir/")))
                });
            }
            if rows.len() != 1 {
                return Err(invalid(format!(
                    "expected one compile command for {} in CMake target '{}', found {}",
                    path.display(),
                    self.name,
                    rows.len()
                )));
            }
            selected.append(&mut rows);
        }
        if selected.is_empty() {
            return Err(invalid(format!(
                "no C files in CMake target '{}'",
                self.name
            )));
        }
        Ok(selected)
    }
}
