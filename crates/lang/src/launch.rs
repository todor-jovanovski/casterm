//! How a program is started under the debugger of its language: the launch request its adapter takes, and what has to be
//! built first.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};

use crate::tools;

/// A debug adapter's launch request. A build runs first, when there is one.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub adapter: &'static str,
    pub build: Option<Build>,
    pub config: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Build {
    Shell(String),
    /// `dotnet test` with these arguments, whose test host waits for the debugger and says which process it is.
    TestHost(Vec<String>),
    /// Cargo with these arguments, which says what program it made. Of several test programs, it is the one that has
    /// the tests that the program's own arguments ask for.
    Cargo(Vec<String>),
}

/// A command that runs what is debugged, and goes on writing.
pub struct Host {
    pub child: Child,
    pub lines: Lines<BufReader<ChildStdout>>,
}

/// Commands that only choose where another one runs.
const RUNNERS: [&str; 4] = ["uv", "poetry", "pdm", "pipenv"];
const NODE: [&str; 9] = ["node", "npm", "npx", "pnpm", "pnpx", "yarn", "bun", "bunx", "tsx"];
/// Cargo's options that take a value of their own.
const CARGO_VALUES: [&str; 18] = [
    "-p",
    "--package",
    "--exclude",
    "--bin",
    "--example",
    "--test",
    "--bench",
    "-F",
    "--features",
    "--target",
    "--target-dir",
    "--manifest-path",
    "--profile",
    "-j",
    "--jobs",
    "--config",
    "--color",
    "-Z",
];

impl Launch {
    /// How a command line is debugged, as one would type it in a folder.
    pub fn of_command(words: &[String], cwd: &Path) -> Result<Self> {
        let words = match words {
            [runner, run, rest @ ..] if RUNNERS.contains(&runner.as_str()) && run == "run" => rest,
            _ => words,
        };
        let (program, arguments) = words.split_first().context("which command?")?;
        let name = Path::new(program).file_name().unwrap_or_default().to_string_lossy().into_owned();
        match name.as_str() {
            "cargo" => Self::cargo(arguments, cwd),
            "go" => Self::go_command(arguments, cwd),
            "pytest" => Ok(Self::python(json!({ "module": "pytest" }), arguments, cwd)),
            "dotnet" => match arguments.split_first() {
                Some((library, rest)) if library.ends_with(".dll") => {
                    Ok(Self::dotnet(&cwd.join(library), rest, json!({}), cwd, None))
                }
                Some((command, rest)) if command == "test" => Ok(Self {
                    adapter: "coreclr",
                    build: Some(Build::TestHost(rest.to_vec())),
                    config: json!({ "type": "coreclr", "request": "attach" }),
                }),
                _ => bail!("start a .NET project by the name of its run configuration, which `runs` lists"),
            },
            name if NODE.contains(&name) => Ok(Self::node(words, cwd)),
            name if name.starts_with("python") => match arguments {
                [flag, module, rest @ ..] if flag == "-m" => Ok(Self::python(json!({ "module": module }), rest, cwd)),
                [file, rest @ ..] if !file.starts_with('-') => {
                    Ok(Self::python(json!({ "program": cwd.join(file) }), rest, cwd))
                }
                _ => bail!("python is debugged with a file, or with `-m` and a module"),
            },
            _ => {
                let own = Some(cwd.join(program)).filter(|path| path.is_file());
                let found = own.or_else(|| tools::find(program, cwd));
                let found = found.with_context(|| format!("there is no program {program}"))?;
                match interpreter(&found).as_deref() {
                    Some("node") => Ok(Self::node(words, cwd)),
                    Some(it) if it.starts_with("python") => {
                        Ok(Self::python(json!({ "program": found }), arguments, cwd))
                    }
                    Some(it) => bail!("{program} is a script for {it}, which has no debugger here"),
                    None => {
                        let config = json!({ "request": "launch", "program": found, "args": arguments, "cwd": cwd });
                        Ok(Self { adapter: "lldb", build: None, config })
                    }
                }
            }
        }
    }

    /// A program of Node's, whose every process is debugged.
    pub fn node(words: &[String], cwd: &Path) -> Self {
        let config = json!({
            "type": "pwa-node", "request": "launch", "runtimeExecutable": words[0], "runtimeArgs": words[1..],
            "cwd": cwd, "console": "internalConsole", "skipFiles": ["<node_internals>/**"],
            // Test runners write past the console.
            "outputCapture": "std",
            // What is installed has maps to sources that nobody has.
            "resolveSourceMapLocations": ["**", "!**/node_modules/**"],
        });
        Self { adapter: "node", build: None, config }
    }

    /// A program or a module of Python, in the environment of its project where it has one.
    pub fn python(what: Value, arguments: &[String], cwd: &Path) -> Self {
        let mut config = json!({
            "type": "python", "request": "launch", "cwd": cwd, "args": arguments, "python": [python_of(cwd)],
            "console": "internalConsole", "justMyCode": true,
        });
        if let (Some(config), Value::Object(what)) = (config.as_object_mut(), what) {
            config.extend(what);
        }
        Self { adapter: "python", build: None, config }
    }

    pub fn dotnet(library: &Path, arguments: &[String], env: Value, cwd: &Path, build: Option<Build>) -> Self {
        let config = json!({
            "type": "coreclr", "request": "launch", "cwd": cwd, "env": env, "program": library, "args": arguments,
        });
        Self { adapter: "coreclr", build, config }
    }

    /// `cargo run` or `cargo test`, with what they take.
    pub fn cargo(arguments: &[String], cwd: &Path) -> Result<Self> {
        let (command, rest) = arguments.split_first().context("cargo run or cargo test?")?;
        let ends = rest.iter().position(|word| word == "--").unwrap_or(rest.len());
        let (own, after) = (&rest[..ends], rest.get(ends + 1..).unwrap_or_default());
        let (mut options, mut words) = (Vec::new(), Vec::new());
        let mut takes_value = false;
        for word in own {
            let is_option = takes_value || word.starts_with('-');
            takes_value = !takes_value && CARGO_VALUES.contains(&word.as_str());
            if is_option { &mut options } else { &mut words }.push(word.clone());
        }
        let is_test = matches!(command.as_str(), "test" | "t");
        let mut build = match command.as_str() {
            "run" | "r" => vec!["build".to_owned()],
            "test" | "t" => vec!["test".to_owned(), "--no-run".to_owned()],
            other => bail!("cargo {other} runs nothing that could be debugged; there are `cargo run` and `cargo test`"),
        };
        build.extend(options);
        words.extend(after.iter().cloned());
        if is_test {
            // One at a time, so that a stop is about one test.
            words.extend(["--test-threads=1".to_owned(), "--nocapture".to_owned()]);
        }
        let config = json!({ "request": "launch", "args": words, "cwd": cwd });
        Ok(Self { adapter: "lldb", build: Some(Build::Cargo(build)), config })
    }

    pub fn go(mode: &str, package: &Path, arguments: &[String], cwd: &Path) -> Self {
        let config = json!({
            "request": "launch", "mode": mode, "program": package, "args": arguments, "cwd": cwd,
            // What it writes comes through the debugger rather than to the debugger's own terminal.
            "outputMode": "remote",
        });
        Self { adapter: "go", build: None, config }
    }

    fn go_command(arguments: &[String], cwd: &Path) -> Result<Self> {
        let (command, rest) = arguments.split_first().context("go run or go test?")?;
        let is_package = |word: &&String| word.starts_with('.') || word.contains('/') && !word.starts_with('-');
        let at = rest.iter().position(|word| is_package(&word));
        let package = at.map_or_else(|| cwd.to_owned(), |at| cwd.join(&rest[at]));
        match command.as_str() {
            "run" => Ok(Self::go("debug", &package, rest.get(at.map_or(0, |at| at + 1)..).unwrap_or_default(), cwd)),
            "test" => {
                let others = rest.iter().enumerate().filter(|(index, _)| Some(*index) != at).map(|(_, word)| word);
                // The test program has go's own flags under another name.
                let flags = others.map(|word| match word.strip_prefix('-') {
                    Some(flag) if !flag.starts_with("test.") => format!("-test.{}", flag.trim_start_matches('-')),
                    _ => word.clone(),
                });
                Ok(Self::go("test", &package, &flags.collect::<Vec<_>>(), cwd))
            }
            other => bail!("go {other} runs nothing that could be debugged; there are `go run` and `go test`"),
        }
    }

    /// Builds what is to be debugged, saying first with which command, and completes the launch request with it. What
    /// is debugged may run in a command that goes on.
    pub async fn build(&mut self, cwd: &Path, tell: impl Fn(&str)) -> Result<Option<Host>> {
        match self.build.take() {
            None => Ok(None),
            Some(Build::Shell(command)) => {
                tell(&format!("$ {command}\n"));
                output(Command::new("sh").args(["-c", &command]).current_dir(cwd)).await.map(|_| None)
            }
            Some(Build::TestHost(arguments)) => {
                tell(&format!("$ dotnet test {}\n", arguments.join(" ")));
                let mut child = Command::new("sh")
                    .args(["-c", "exec dotnet test \"$@\" 2>&1", "sh"])
                    .args(&arguments)
                    .current_dir(cwd)
                    // For VSTest, without a stop of its own once the debugger is there, and for Microsoft's newer one.
                    .envs([("VSTEST_HOST_DEBUG", "1"), ("VSTEST_DEBUG_NOBP", "1")])
                    .env("TESTINGPLATFORM_WAIT_ATTACH_DEBUGGER", "1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()?;
                let mut lines = BufReader::new(child.stdout.take().context("dotnet has no output")?).lines();
                while let Some(line) = lines.next_line().await? {
                    tell(&format!("{line}\n"));
                    if let Some(host) = process_in(&line) {
                        self.config["processId"] = json!(host);
                        return Ok(Some(Host { child, lines }));
                    }
                }
                bail!("dotnet test ended before there was a test to debug")
            }
            Some(Build::Cargo(arguments)) => {
                tell(&format!("$ cargo {}\n", arguments.join(" ")));
                let format = "--message-format=json-render-diagnostics";
                let built = output(Command::new("cargo").args(&arguments).arg(format).current_dir(cwd)).await?;
                let made = built.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
                let programs: Vec<String> =
                    made.filter_map(|made| made["executable"].as_str().map(str::to_owned)).collect();
                self.config["program"] = json!(self.wanted(programs).await.context("cargo made no program")?);
                self.config["initCommands"] = json!(rust_values(cwd).await);
                Ok(None)
            }
        }
    }

    /// The program that has the tests the arguments ask for, where there are several.
    async fn wanted(&self, programs: Vec<String>) -> Option<String> {
        if programs.len() > 1 {
            let arguments: Vec<&str> = self.config["args"].as_array()?.iter().filter_map(Value::as_str).collect();
            for program in &programs {
                let listed = output(Command::new(program).args(&arguments).arg("--list")).await.unwrap_or_default();
                if listed.lines().any(|line| line.ends_with(": test")) {
                    return Some(program.clone());
                }
            }
        }
        programs.into_iter().next()
    }
}

/// The process a test host says it is, as in `Process Id: 4242, Name: dotnet`.
fn process_in(line: &str) -> Option<u32> {
    let (_, after) = line.split_once("Process Id: ")?;
    after.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// What a command writes, or all it said where it fails.
async fn output(command: &mut Command) -> Result<String> {
    let done = command.stdin(Stdio::null()).kill_on_drop(true).output().await?;
    if !done.status.success() {
        let said = [done.stderr, done.stdout].concat();
        bail!("the build failed:\n{}", String::from_utf8_lossy(&said).trim());
    }
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

/// Has LLDB show Rust's strings and collections as what they hold, as `rust-lldb` does.
async fn rust_values(cwd: &Path) -> Vec<String> {
    let sysroot = output(Command::new("rustc").args(["--print", "sysroot"]).current_dir(cwd)).await.unwrap_or_default();
    let folder = Path::new(sysroot.trim()).join("lib/rustlib/etc");
    let (lookup, commands) = (folder.join("lldb_lookup.py"), folder.join("lldb_commands"));
    let import = lookup.is_file().then(|| format!("command script import \"{}\"", lookup.display()));
    let source = commands.is_file().then(|| format!("command source -s 0 \"{}\"", commands.display()));
    import.into_iter().chain(source).collect()
}

/// The Python of the project around a folder, or else the one there is.
pub fn python_of(cwd: &Path) -> String {
    let own = tools::around(cwd).map(|folder| folder.join(".venv/bin/python")).find(|python| python.is_file());
    own.map_or_else(|| "python3".into(), |python: PathBuf| python.to_string_lossy().into_owned())
}

/// What runs a script, by its first line.
fn interpreter(file: &Path) -> Option<String> {
    use std::io::Read;
    let mut start = [0; 256];
    let read = std::fs::File::open(file).ok()?.read(&mut start).ok()?;
    let line = String::from_utf8_lossy(&start[..read]).lines().next()?.strip_prefix("#!")?.to_owned();
    let last = line.split_whitespace().find(|word| !word.starts_with('-') && !word.ends_with("/env"))?;
    Some(Path::new(last).file_name()?.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(command: &str) -> Launch {
        let words: Vec<String> = command.split(' ').map(Into::into).collect();
        Launch::of_command(&words, Path::new("/project")).unwrap()
    }

    #[test]
    fn a_command_is_debugged_by_its_language() {
        let node = launch("npx vitest run cart");
        assert_eq!((node.adapter, &node.config["runtimeExecutable"]), ("node", &json!("npx")));
        assert_eq!(node.config["runtimeArgs"], json!(["vitest", "run", "cart"]));
        let python = launch("uv run pytest -k total");
        assert_eq!((python.adapter, &python.config["module"]), ("python", &json!("pytest")));
        assert_eq!(python.config["args"], json!(["-k", "total"]));
        assert_eq!(launch("python3 -m app --debug").config["args"], json!(["--debug"]));
        assert_eq!(launch("python main.py").config["program"], json!("/project/main.py"));
        assert!(Launch::of_command(&["nowhere".into()], Path::new("/project")).is_err());
    }

    #[test]
    fn cargo_builds_with_its_options_and_the_program_gets_the_rest() {
        let test = launch("cargo test -p casterm parses --release -- --exact");
        let build = ["test", "--no-run", "-p", "casterm", "--release"].map(String::from).to_vec();
        assert_eq!(test.build, Some(Build::Cargo(build)));
        assert_eq!(test.config["args"], json!(["parses", "--exact", "--test-threads=1", "--nocapture"]));
        let run = launch("cargo run --bin app -- serve");
        assert_eq!(run.build, Some(Build::Cargo(["build", "--bin", "app"].map(String::from).to_vec())));
        assert_eq!(run.config["args"], json!(["serve"]));
    }

    #[test]
    fn go_tests_are_of_a_package_with_flags_the_test_program_knows() {
        let test = launch("go test ./cart -run TestTotal -v");
        assert_eq!((test.adapter, &test.config["mode"]), ("go", &json!("test")));
        assert_eq!(test.config["program"], json!("/project/./cart"));
        assert_eq!(test.config["args"], json!(["-test.run", "TestTotal", "-test.v"]));
        assert_eq!(launch("go run ./cmd/app serve").config["args"], json!(["serve"]));
    }

    #[test]
    fn a_dotnet_test_waits_for_the_debugger_and_says_where() {
        let test = launch("dotnet test --filter Adds_up");
        assert_eq!(test.build, Some(Build::TestHost(vec!["--filter".into(), "Adds_up".into()])));
        assert_eq!(test.config["request"], "attach");
        assert_eq!(process_in("Process Id: 84823, Name: dotnet"), Some(84823));
        assert_eq!(process_in("Total tests: 2"), None);
    }
}
