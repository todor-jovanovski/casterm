//! What Roslyn loads for a C# file: it loads what it is told to, and knows nothing of a file outside it.

use std::path::{Path, PathBuf};

use tokio::process::Command;

use crate::tools::{around, holds};

/// The solution to load for a file, or its project where no solution holds that: one that is `loaded` already, else the
/// nearest, else the largest in the repository.
pub async fn target(file: &Path, loaded: &[PathBuf]) -> Option<PathBuf> {
    let project = around(file).find_map(|folder| holds(folder, "*.csproj"))?;
    let largest = |solutions: Vec<PathBuf>| {
        let sized = solutions.into_iter().filter_map(|solution| Some((projects(&solution, &project)?, solution)));
        sized.max_by(|(a, left), (b, right)| a.cmp(b).then(right.cmp(left))).map(|(_, solution)| solution)
    };
    if let Some(solution) = loaded.iter().find(|solution| projects(solution, &project).is_some()) {
        return Some(solution.clone());
    }
    if let Some(nearest) = around(file).find_map(|folder| largest(solutions_in(folder))) {
        return Some(nearest);
    }
    Some(largest(solutions_of_repository(&project).await).unwrap_or(project))
}

fn is_solution(path: &Path) -> bool {
    path.extension().is_some_and(|ending| ending == "sln" || ending == "slnx")
}

fn solutions_in(folder: &Path) -> Vec<PathBuf> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    files.filter(|path| is_solution(path)).collect()
}

async fn solutions_of_repository(project: &Path) -> Vec<PathBuf> {
    let Some(root) = around(project).find(|folder| folder.join(".git").exists()) else { return Vec::new() };
    let mut git = Command::new("git");
    git.arg("-C").arg(root).args(["ls-files", "-z", "--cached", "--others", "--exclude-standard", "*.sln", "*.slnx"]);
    let listed = git.output().await.map(|output| output.stdout).unwrap_or_default();
    String::from_utf8_lossy(&listed).split_terminator('\0').map(|path| root.join(path)).collect()
}

/// How many projects a solution holds, where this is one of them.
fn projects(solution: &Path, project: &Path) -> Option<usize> {
    // Both formats have a project's path from the solution's folder in quotes, the older one with backslashes.
    let text = std::fs::read_to_string(solution).ok()?.replace('\\', "/").to_lowercase();
    let path = between(solution.parent()?, project).to_lowercase();
    text.contains(&format!("\"{path}\"")).then(|| text.matches("proj\"").count())
}

/// The way from a folder to a file, by both their whole paths.
fn between(folder: &Path, file: &Path) -> String {
    let shared = folder.components().zip(file.components()).take_while(|(a, b)| a == b).count();
    let up = folder.components().skip(shared).map(|_| "..".into());
    let down = file.components().skip(shared).map(|part| part.as_os_str().to_string_lossy());
    up.chain(down).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = r#"Project("{FAE0}") = "App", "src\App\App.csproj", "{1}""#;
    const TESTS: &str = r#"Project("{FAE0}") = "Tests", "tests\Tests.csproj", "{2}""#;

    #[tokio::test]
    async fn a_file_is_answered_about_from_the_nearest_solution_that_holds_it() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let make = |path: &str, text: &str| {
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            std::fs::write(root.join(path), text).unwrap();
        };
        make("src/App/App.csproj", "");
        make("tests/Tests.csproj", "");
        make("tools/Tool.csproj", "");
        make("App.sln", APP);
        make("All.sln", &format!("{APP}\r\n{TESTS}"));
        make("Other.slnx", r#"<Solution><Project Path="tools/Other.csproj" /></Solution>"#);
        make("build/Build.slnx", r#"<Solution><Project Path="../tools/Tool.csproj" /></Solution>"#);
        let found = async |file: &str, loaded: &[&str]| {
            let loaded: Vec<PathBuf> = loaded.iter().map(|path| root.join(path)).collect();
            let target = target(&root.join(file), &loaded).await;
            target.map(|target| target.strip_prefix(root).unwrap().display().to_string())
        };
        assert_eq!(found("src/App/Views/Home.cs", &[]).await.as_deref(), Some("All.sln"));
        assert_eq!(found("src/App/Views/Home.cs", &["App.sln"]).await.as_deref(), Some("App.sln"));
        assert_eq!(found("tests/Test.cs", &["App.sln"]).await.as_deref(), Some("All.sln"));
        assert_eq!(found("tools/Tool.cs", &[]).await.as_deref(), Some("tools/Tool.csproj"));
        assert_eq!(found("notes.cs", &[]).await, None);
        let made = Command::new("git").arg("-C").arg(root).args(["init", "-q"]).status().await.unwrap();
        assert!(made.success());
        assert_eq!(found("tools/Tool.cs", &[]).await.as_deref(), Some("build/Build.slnx"));
    }
}
