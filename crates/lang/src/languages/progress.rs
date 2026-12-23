//! What a language server is doing, and so whether it knows the project yet. What it answers while it loads is often
//! wrong, such as that nothing uses a symbol.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;

/// How long a server has begun nothing new once it has loaded, since it loads in steps with moments between them.
pub const QUIET: Duration = Duration::from_millis(500);
/// Work that a server said nothing about for this long is work it forgot to end.
const FORGOTTEN: Duration = Duration::from_secs(60);

pub struct Progress {
    /// Whether it can be asked anything yet.
    started: bool,
    /// Whether it has loaded, of a server that says so itself.
    loaded: Option<bool>,
    /// Its work under way, by the token it goes by.
    work: BTreeMap<String, Work>,
    changed: Instant,
}

struct Work {
    title: String,
    message: String,
    percentage: Option<u64>,
    at: Instant,
}

impl Progress {
    /// Of a server that has only just started, and may be known to say when it has loaded.
    pub fn new(loaded: Option<bool>) -> Self {
        Self { started: false, loaded, work: BTreeMap::new(), changed: Instant::now() }
    }

    pub fn started(&mut self) {
        (self.started, self.changed) = (true, Instant::now());
    }

    /// Takes what a server says itself of whether it has loaded.
    pub fn loaded(&mut self, loaded: bool) {
        (self.loaded, self.changed) = (Some(loaded), Instant::now());
    }

    /// Nothing is to be waited for from a server that has ended.
    pub fn ended(&mut self) {
        *self = Self { started: true, ..Self::new(Some(true)) };
    }

    /// Takes a `$/progress` notification.
    pub fn told(&mut self, params: &Value) {
        let (token, value) = (params["token"].to_string(), &params["value"]);
        self.changed = Instant::now();
        if value["kind"] == "end" {
            self.work.remove(&token);
            return;
        }
        let new = || Work { title: String::new(), message: String::new(), percentage: None, at: Instant::now() };
        let work = self.work.entry(token).or_insert_with(new);
        work.at = Instant::now();
        if let Some(title) = value["title"].as_str() {
            title.clone_into(&mut work.title);
        }
        if let Some(message) = value["message"].as_str() {
            message.clone_into(&mut work.message);
        }
        work.percentage = value["percentage"].as_u64().or(work.percentage);
    }

    /// What it has to do before it can be asked anything.
    pub fn starting(&self) -> Option<String> {
        (!self.started).then(|| "starting".into())
    }

    /// What it says it is doing.
    pub fn doing(&self) -> Option<String> {
        if !self.started {
            return self.starting();
        }
        let work = self.work.values().find(|work| work.at.elapsed() < FORGOTTEN)?;
        let mut words = if work.message.starts_with(&work.title) {
            work.message.clone()
        } else {
            format!("{} {}", work.title, work.message).trim().to_owned()
        };
        if let Some(percentage) = work.percentage {
            words.push_str(&format!(" {percentage}%"));
        }
        Some(words)
    }

    /// What it has to do before its answers are whole, if anything.
    pub fn loading(&self) -> Option<String> {
        let loading = match self.loaded {
            Some(loaded) => !loaded,
            None => self.doing().is_some() || self.changed.elapsed() < QUIET,
        };
        (loading || !self.started).then(|| self.doing().unwrap_or_else(|| "loading the project".into()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_server_has_loaded_once_it_began_nothing_new_for_a_moment() {
        let mut progress = Progress::new(None);
        let work = |token: &str, value: Value| json!({ "token": token, "value": value });
        assert_eq!(progress.loading().as_deref(), Some("starting"));
        progress.started();
        progress.told(&work("1", json!({ "kind": "begin", "title": "Loading", "percentage": 0 })));
        progress.told(&work("1", json!({ "kind": "report", "message": "a.sln", "percentage": 50 })));
        assert_eq!(progress.loading().as_deref(), Some("Loading a.sln 50%"));
        progress.told(&work("1", json!({ "kind": "end" })));
        assert_eq!(progress.doing(), None);
        assert!(progress.loading().is_some(), "the next step may be about to begin");
        tokio::time::advance(QUIET).await;
        assert_eq!(progress.loading(), None);
        progress.told(&work("2", json!({ "kind": "begin", "title": "Indexing" })));
        assert!(progress.loading().is_some());
        tokio::time::advance(FORGOTTEN).await;
        assert_eq!(progress.loading(), None, "a server that never ends its work is not waited for");
    }

    #[test]
    fn a_server_that_says_whether_it_has_loaded_is_believed() {
        let mut progress = Progress::new(Some(false));
        progress.started();
        assert_eq!(progress.loading().as_deref(), Some("loading the project"));
        progress.loaded(true);
        progress.told(&json!({ "token": 1, "value": { "kind": "begin", "title": "cargo check" } }));
        assert_eq!(progress.loading(), None);
    }
}
