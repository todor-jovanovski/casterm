//! Finding things: a project's files and the lines in them, without what git ignores, and names by some of their
//! letters.

use std::cmp::Reverse;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use casterm_proto::paths;
use grep::regex::RegexMatcherBuilder;
use grep::searcher::SearcherBuilder;
use grep::searcher::sinks::Lossy;
use ignore::{WalkBuilder, WalkState};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// A line of a file, as a list of them shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: PathBuf,
    pub line: u32,
    pub text: String,
}

/// Whether a folder may be a project's. One that has the user's home in it, or is that, is none: it holds all there is,
/// and the system asks the user before it lets anyone look into some of that.
pub fn is_project(folder: &Path) -> bool {
    !paths::user_home().starts_with(folder)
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
pub fn lines(root: &Path, query: &str) -> Vec<Place> {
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
                let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
                let text = text.trim().chars().take(300).collect();
                found.push(Place { path: path.to_owned(), line: line as u32, text });
                full.store(found.len() >= MOST_MATCHES, Ordering::Relaxed);
                Ok(found.len() < MOST_MATCHES)
            });
            let _ = searcher.search_path(matcher, path, sink);
            WalkState::Continue
        })
    });
    let mut found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    found.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    found
}

/// Something to find by name.
pub struct Named<'a> {
    pub name: &'a str,
    /// Where it is, such as a file's folder, which can be typed too.
    pub place: &'a str,
    /// Whether it comes before others that match as well.
    pub first: bool,
}

/// Which of some things match what someone typed, the best first. Case only counts when the query has capitals, and
/// words match in any order.
pub fn matching<'a>(query: &str, things: impl Iterator<Item = Named<'a>>) -> Vec<usize> {
    /// About as much as a letter that starts a word is worth.
    const LEAD: u32 = 16;
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let (mut letters, mut whole) = (Vec::new(), String::new());
    let mut found: Vec<(Reverse<u32>, usize, usize)> = things
        .enumerate()
        .filter_map(|(index, Named { name, place, first })| {
            let own = pattern.score(Utf32Str::new(name, &mut letters), &mut matcher).map(|score| score + LEAD);
            let score = own.or_else(|| {
                whole.clear();
                whole.extend([place, "/", name]);
                pattern.score(Utf32Str::new(&whole, &mut letters), &mut matcher)
            })?;
            Some((Reverse(score + if first { LEAD } else { 0 }), name.len(), index))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(.., index)| index).collect()
}

/// What a word that someone began to type may become: a name that has its letters in order.
fn beginning(word: &str) -> Pattern {
    Pattern::new(word, CaseMatching::Ignore, Normalization::Smart, AtomKind::Fuzzy)
}

/// Which of some names a word may become, the best first, and those as good as each other in the order they came.
pub fn completing<'a>(word: &str, names: impl Iterator<Item = &'a str>) -> Vec<usize> {
    let (mut matcher, pattern, mut letters) = (Matcher::new(Config::DEFAULT), beginning(word), Vec::new());
    let score = |(index, name)| Some((pattern.score(Utf32Str::new(name, &mut letters), &mut matcher)?, index));
    let mut found: Vec<(u32, usize)> = names.enumerate().filter_map(score).collect();
    found.sort_by_key(|(score, _)| Reverse(*score));
    found.into_iter().map(|(_, index)| index).collect()
}

/// The letters of a name that make a word possible, by their bytes.
pub fn letters_of(word: &str, name: &str) -> Vec<Range<usize>> {
    let (mut letters, mut indices) = (Vec::new(), Vec::new());
    let mut matcher = Matcher::new(Config::DEFAULT);
    beginning(word).indices(Utf32Str::new(name, &mut letters), &mut matcher, &mut indices);
    let letter = |index: u32| name.char_indices().nth(index as usize).map(|(at, c)| at..at + c.len_utf8());
    indices.into_iter().filter_map(letter).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_becomes_the_names_that_have_its_letters() {
        let names = ["AbortController", "Aggregate", "greeting", "greet", "getRecord"];
        let found =
            |word: &str| completing(word, names.into_iter()).into_iter().map(|it| names[it]).collect::<Vec<_>>();
        assert_eq!(found("gre"), ["greeting", "greet", "getRecord", "Aggregate"]);
        assert_eq!(found(""), names);
        assert_eq!(letters_of("gr", "getRecord"), [0..1, 3..4]);
    }

    fn order<'a>(query: &str, paths: &[&'a str]) -> Vec<&'a str> {
        let named = paths.iter().map(|path| {
            let (place, name) = path.rsplit_once('/').unwrap_or(("", path));
            Named { name, place, first: false }
        });
        matching(query, named).into_iter().map(|index| paths[index]).collect()
    }

    #[test]
    fn names_and_word_starts_win() {
        assert_eq!(order("main", &["main/other/file.txt", "src/domain/index.rs", "src/main.rs"])[0], "src/main.rs");
        assert_eq!(order("tb", &["src/table.rs", "src/tab_bar.rs"])[0], "src/tab_bar.rs");
        assert_eq!(order("mod git", &["panes/git/mod.rs", "panes/mod.rs"]), ["panes/git/mod.rs"]);
        assert!(order("xyz", &["main.rs"]).is_empty());
    }

    #[test]
    fn what_holds_everything_is_no_project() {
        let home = paths::user_home();
        assert!(![&home, home.parent().unwrap(), Path::new("/")].into_iter().any(is_project));
        assert!(is_project(&home.join("projects")) && is_project(Path::new("/elsewhere")));
    }
}
