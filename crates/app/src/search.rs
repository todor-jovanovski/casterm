//! The files of a project and the lines in them, leaving out what git ignores.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use grep::regex::RegexMatcherBuilder;
use grep::searcher::SearcherBuilder;
use grep::searcher::sinks::Lossy;
use ignore::{WalkBuilder, WalkState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub path: PathBuf,
    /// From 1.
    pub line: u32,
    pub text: String,
}

/// More files or matches than anyone reads.
const MOST_FILES: usize = 100_000;
const MOST_MATCHES: usize = 1000;

fn walk(root: &Path) -> WalkBuilder {
    let mut walk = WalkBuilder::new(root);
    walk.hidden(false).filter_entry(|entry| entry.file_name() != ".git");
    walk
}

/// The project's files, as paths from its root.
pub fn files(root: &Path) -> Vec<PathBuf> {
    walk(root)
        .build()
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.path().strip_prefix(root).ok().map(Path::to_owned))
        .take(MOST_FILES)
        .collect()
}

/// Lines that match a pattern, or that hold it as it is when it is no pattern. Case counts when the query has capitals.
pub fn lines(root: &Path, query: &str) -> Vec<Match> {
    let mut matcher = RegexMatcherBuilder::new();
    matcher.case_smart(true);
    let Ok(matcher) = matcher.build(query).or_else(|_| matcher.fixed_strings(true).build(query)) else {
        return Vec::new();
    };
    let found = Mutex::new(Vec::new());
    let full = AtomicBool::new(false);
    walk(root).build_parallel().run(|| {
        let mut searcher = SearcherBuilder::new().binary_detection(grep::searcher::BinaryDetection::quit(0)).build();
        let (matcher, found, full) = (&matcher, &found, &full);
        Box::new(move |entry| {
            if full.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }
            let Ok(entry) = entry else { return WalkState::Continue };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                return WalkState::Continue;
            }
            let path = entry.path();
            let sink = Lossy(|line, text| {
                let mut found = found.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let text = text.trim().chars().take(300).collect();
                found.push(Match { path: path.to_owned(), line: line as u32, text });
                full.store(found.len() >= MOST_MATCHES, Ordering::Relaxed);
                Ok(found.len() < MOST_MATCHES)
            });
            let _ = searcher.search_path(matcher, path, sink);
            WalkState::Continue
        })
    });
    let mut found = found.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    found.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    found
}
