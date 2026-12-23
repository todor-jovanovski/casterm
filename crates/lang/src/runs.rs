//! How a project runs: what its own files say can be started, and what the user added in `runs.toml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::tools::holds;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Run {
    /// What it is started by, such as `npm:dev` or `cargo:server`.
    pub name: String,
    /// The command line, as one would type it.
    pub command: String,
    pub cwd: PathBuf,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// How to start it under a debugger, where Casterm knows.
    #[serde(skip)]
    pub debug: Option<Launch>,
}

/// A debug adapter's launch request. A build runs first, when there is one.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub adapter: &'static str,
    pub build: Option<String>,
    pub config: Value,
}

#[derive(Deserialize)]
struct RunFile {
    #[serde(default)]
    runs: Vec<OwnRun>,
}

#[derive(Deserialize)]
struct OwnRun {
    name: String,
    command: String,
    cwd: Option<PathBuf>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

/// Folders below the root that are looked at, and how deep.
const DEPTH: usize = 4;
const SKIPPED: [&str; 10] =
    ["node_modules", "target", "dist", "build", "bin", "obj", "vendor", "venv", "Pods", "__pycache__"];

/// Every run configuration of a project, the user's own first and then those nearest to its root. `added` is where
/// the user's `runs.toml` may be, besides the project's `.casterm` folder.
pub fn find(root: &Path, added: &Path) -> Vec<Run> {
    let mut runs = Vec::new();
    for file in [root.join(".casterm/runs.toml"), added.join("runs.toml")] {
        runs.extend(own(&file, root));
    }
    let mut folders = vec![root.to_owned()];
    collect(root, DEPTH, &mut folders);
    for folder in folders {
        let inside = folder.strip_prefix(root).unwrap_or(&folder).to_string_lossy().into_owned();
        let place =
            Place { root, folder: &folder, prefix: if inside.is_empty() { inside } else { format!("{inside}/") } };
        runs.extend(place.npm());
        runs.extend(place.cargo());
        runs.extend(place.dotnet());
        runs.extend(place.go());
        runs.extend(place.python());
        runs.extend(place.targets());
        runs.extend(place.compose());
    }
    let mut seen = std::collections::HashSet::new();
    runs.retain(|run| seen.insert(run.name.clone()));
    runs
}

fn collect(folder: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let mut inside: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.') && !SKIPPED.contains(&name.as_ref())
        })
        .map(|entry| entry.path())
        .collect();
    inside.sort();
    for folder in inside {
        found.push(folder.clone());
        if depth > 1 {
            collect(&folder, depth - 1, found);
        }
    }
}

fn own(file: &Path, root: &Path) -> Vec<Run> {
    let Ok(text) = std::fs::read_to_string(file) else { return Vec::new() };
    let runs = toml::from_str::<RunFile>(&text).map(|file| file.runs).unwrap_or_else(|error| {
        eprintln!("{} is ignored: {error}", file.display());
        Vec::new()
    });
    runs.into_iter()
        .map(|run| Run {
            name: run.name,
            command: run.command,
            cwd: run.cwd.map_or_else(|| root.to_owned(), |cwd| root.join(cwd)),
            env: run.env,
            debug: None,
        })
        .collect()
}

struct Place<'a> {
    root: &'a Path,
    folder: &'a Path,
    /// The folder's path from the root with a slash after it, empty for the root itself.
    prefix: String,
}

impl Place<'_> {
    fn run(&self, kind: &str, name: &str, command: String, debug: Option<Launch>) -> Run {
        Run {
            name: format!("{kind}:{}{name}", self.prefix),
            command,
            cwd: self.folder.to_owned(),
            env: BTreeMap::new(),
            debug,
        }
    }

    fn read(&self, file: &str) -> Option<String> {
        std::fs::read_to_string(self.folder.join(file)).ok()
    }

    fn npm(&self) -> Vec<Run> {
        let Some(package) = self.read("package.json").and_then(|text| serde_json::from_str::<Value>(&text).ok()) else {
            return Vec::new();
        };
        // The nearest lockfile says which package manager the project uses.
        let managers = [("bun.lock", "bun"), ("bun.lockb", "bun"), ("pnpm-lock.yaml", "pnpm"), ("yarn.lock", "yarn")];
        let manager = self
            .folder
            .ancestors()
            .take_while(|folder| folder.starts_with(self.root))
            .find_map(|folder| managers.iter().find(|(file, _)| folder.join(file).exists()))
            .map_or("npm", |(_, manager)| manager);
        let scripts = package["scripts"].as_object().cloned().unwrap_or_default();
        scripts
            .keys()
            .map(|script| {
                let config = json!({
                    "type": "pwa-node", "request": "launch", "runtimeExecutable": manager,
                    "runtimeArgs": ["run", script], "cwd": self.folder, "console": "internalConsole",
                    "skipFiles": ["<node_internals>/**"],
                });
                let debug = Launch { adapter: "node", build: None, config };
                self.run("npm", script, format!("{manager} run {script}"), Some(debug))
            })
            .collect()
    }

    fn cargo(&self) -> Vec<Run> {
        let Some(manifest) = self.read("Cargo.toml").and_then(|text| text.parse::<toml::Table>().ok()) else {
            return Vec::new();
        };
        let Some(package) = manifest.get("package").and_then(|it| it.get("name")).and_then(toml::Value::as_str) else {
            return Vec::new();
        };
        let bins = manifest.get("bin").and_then(toml::Value::as_array).into_iter().flatten();
        let mut names: Vec<String> =
            bins.filter_map(|bin| bin.get("name").and_then(toml::Value::as_str)).map(Into::into).collect();
        if self.folder.join("src/main.rs").exists() && names.is_empty() {
            names.push(package.to_owned());
        }
        for entry in std::fs::read_dir(self.folder.join("src/bin")).into_iter().flatten().flatten() {
            names.extend(entry.path().file_stem().map(|name| name.to_string_lossy().into_owned()));
        }
        let workspace = self
            .folder
            .ancestors()
            .take_while(|folder| folder.starts_with(self.root))
            .filter(|folder| folder.join("Cargo.toml").exists())
            .last()
            .unwrap_or(self.folder);
        names
            .into_iter()
            .map(|bin| {
                let program = workspace.join("target/debug").join(&bin);
                let debug = Launch {
                    adapter: "lldb",
                    build: Some(format!("cargo build -p {package} --bin {bin}")),
                    config: json!({ "request": "launch", "program": program, "cwd": self.root }),
                };
                Run {
                    name: format!("cargo:{bin}"),
                    ..self.run("cargo", "", format!("cargo run -p {package} --bin {bin}"), Some(debug))
                }
            })
            .collect()
    }

    fn dotnet(&self) -> Vec<Run> {
        let Some(project) = holds(self.folder, "*.csproj") else { return Vec::new() };
        let text = std::fs::read_to_string(&project).unwrap_or_default();
        let name = project.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let runs = text.contains("Sdk.Web") || text.contains("<OutputType>Exe") || text.contains("Sdk.Worker");
        if !runs {
            return Vec::new();
        }
        let framework =
            Regex::new(r"<TargetFrameworks?>([^<;]+)").ok().and_then(|it| Some(it.captures(&text)?[1].to_owned()));
        let launch = |env: Value| Launch {
            adapter: "coreclr",
            build: Some("dotnet build".into()),
            config: json!({
                "type": "coreclr", "request": "launch", "cwd": self.folder, "env": env,
                "program": self.folder.join(format!("bin/Debug/{}/{name}.dll", framework.clone().unwrap_or_default())),
            }),
        };
        let settings = self.read("Properties/launchSettings.json");
        // The file may start with a byte order mark, which JSON does not know.
        let settings =
            settings.and_then(|text| serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok());
        let profiles = settings.and_then(|settings| settings["profiles"].as_object().cloned()).unwrap_or_default();
        let mut found: Vec<Run> = profiles
            .iter()
            .filter(|(_, profile)| profile["commandName"] == "Project")
            .map(|(profile, settings)| {
                let mut env = settings["environmentVariables"].as_object().cloned().unwrap_or_default();
                if let Some(urls) = settings["applicationUrl"].as_str() {
                    env.insert("ASPNETCORE_URLS".into(), urls.into());
                }
                let label = if profile == &name { name.clone() } else { format!("{name} {profile}") };
                Run {
                    name: format!("dotnet:{label}"),
                    ..self.run("", "", format!("dotnet run --launch-profile \"{profile}\""), Some(launch(env.into())))
                }
            })
            .collect();
        if found.is_empty() {
            found.push(Run {
                name: format!("dotnet:{name}"),
                ..self.run("", "", "dotnet run".into(), Some(launch(json!({}))))
            });
        }
        found
    }

    fn go(&self) -> Vec<Run> {
        let module =
            self.folder.ancestors().take_while(|it| it.starts_with(self.root)).find(|it| it.join("go.mod").exists());
        let main = self.read("main.go").is_some_and(|text| text.contains("package main"));
        let Some(module) = module.filter(|_| main) else { return Vec::new() };
        let name = self.folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let config = json!({ "request": "launch", "mode": "debug", "program": self.folder, "cwd": module });
        let debug = Launch { adapter: "go", build: None, config };
        vec![Run { name: format!("go:{name}"), ..self.run("", "", "go run .".into(), Some(debug)) }]
    }

    fn python(&self) -> Vec<Run> {
        let python = if self.root.join(".venv/bin/python").exists() {
            self.root.join(".venv/bin/python").to_string_lossy().into_owned()
        } else {
            "python3".to_owned()
        };
        [("manage.py", "runserver"), ("main.py", ""), ("app.py", "")]
            .into_iter()
            .filter(|(file, _)| self.folder.join(file).exists())
            .map(|(file, arguments)| {
                let config = json!({
                    "type": "python", "request": "launch", "program": self.folder.join(file), "cwd": self.folder,
                    "args": arguments.split_whitespace().collect::<Vec<_>>(), "python": [python],
                    "console": "internalConsole", "justMyCode": true,
                });
                let debug = Launch { adapter: "python", build: None, config };
                self.run("python", file, format!("{python} {file} {arguments}").trim_end().to_owned(), Some(debug))
            })
            .collect()
    }

    /// Make's targets and just's recipes.
    fn targets(&self) -> Vec<Run> {
        let tools = [("Makefile", "make"), ("makefile", "make"), ("justfile", "just"), ("Justfile", "just")];
        let mut found = Vec::new();
        for (file, tool) in tools {
            let Some(text) = self.read(file) else { continue };
            let pattern = if tool == "make" {
                r"(?m)^([A-Za-z0-9][\w./-]*)\s*:(?:[^=]|$)"
            } else {
                r"(?m)^@?([a-z][\w-]*)[^:=\n]*:(?:[^=]|$)"
            };
            let Ok(pattern) = Regex::new(pattern) else { continue };
            let names =
                pattern.captures_iter(&text).map(|found| found[1].to_owned()).filter(|name| !name.contains('.'));
            found.extend(names.map(|name| self.run(tool, &name, format!("{tool} {name}"), None)));
        }
        found
    }

    fn compose(&self) -> Vec<Run> {
        let files = ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"];
        files
            .into_iter()
            .find(|file| self.folder.join(file).exists())
            .map(|file| self.run("compose", "up", format!("docker compose -f {file} up"), None))
            .into_iter()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_says_what_it_can_run() {
        let folder = tempfile::tempdir().unwrap();
        let write = |file: &str, text: &str| {
            let path = folder.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("package.json", r#"{"scripts":{"dev":"vite","build":"vite build"}}"#);
        write("pnpm-lock.yaml", "");
        write("Makefile", "VAR := 1\ntest: build\n\tgo\n.PHONY: test\n");
        write("api/Cargo.toml", "[package]\nname = \"api\"\n");
        write("api/src/main.rs", "");
        write("web/Web.csproj", r#"<Project Sdk="Microsoft.NET.Sdk.Web"><TargetFramework>net10.0</TargetFramework>"#);
        write("web/Properties/launchSettings.json", "\u{feff}{\"profiles\":{\"https\":{\"commandName\":\"Project\"}}}");
        write(".casterm/runs.toml", "[[runs]]\nname = \"all\"\ncommand = \"./all.sh\"\n");
        let runs = find(folder.path(), Path::new("/nowhere"));
        let commands: BTreeMap<&str, &str> = runs.iter().map(|run| (run.name.as_str(), run.command.as_str())).collect();
        assert_eq!(runs[0].name, "all");
        assert_eq!(commands["npm:dev"], "pnpm run dev");
        assert_eq!(commands["make:test"], "make test");
        assert_eq!(commands["cargo:api"], "cargo run -p api --bin api");
        assert_eq!(commands["dotnet:Web https"], "dotnet run --launch-profile \"https\"");
        assert_eq!(commands.len(), 6);
    }
}
