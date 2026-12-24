//! What agents do with a page: the actions of `casterm browser`, one at a time, each answered with what it changed.

use std::collections::{HashSet, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use casterm_proto::request::Browse;
use casterm_proto::{PaneId, Request, paths};
use futures::FutureExt;
use gpui_kit::*;
use serde_json::{Value, json};
use wry::WebView as Page;

use super::heard::{Asks, Dialog};
use super::input::{self, Mouse, Place};
use super::outline::{self, Change};
use super::page::{self, World};
use super::{BLANK, BrowserPane};
use crate::window::hub::ask;
use crate::window::motion;

const SCRIPT: &str = include_str!("page.js");
/// How long a page may take to answer, which is longer than it waits for an element to be ready.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
/// How long a script of the agent's own may wait for something.
const EVALUATES_WITHIN: Duration = Duration::from_secs(30);
const LOADS_WITHIN: Duration = Duration::from_secs(20);
/// How long a page may take to say what an agent waits for.
const SAYS_WITHIN: Duration = Duration::from_secs(30);
/// What an action started is over once nothing changed for this long, or after `SETTLES_WITHIN` at last.
const RESTS: f64 = 150.0;
const SETTLES_WITHIN: Duration = Duration::from_secs(4);
const LOOKS: Duration = Duration::from_millis(50);
/// How long a page that nobody sees goes on after an agent used it.
const STAYS_AWAKE: Duration = Duration::from_secs(20);
/// How much of a page an answer carries: when it was asked for, and beside something else.
const WHOLE: usize = 24_000;
const BESIDE: usize = 10_000;
const LOGS: usize = 500;
/// How long after a click of the user's a page may ask them about it.
const ANSWERS_FOR_A_CLICK: Duration = Duration::from_secs(5);
/// How wide a picture may be.
const WIDEST: f64 = 1600.0;

/// What the pane knows of the agents that use its page.
#[derive(Default)]
pub struct Agents {
    turn: Rc<futures::lock::Mutex<()>>,
    /// The page as an agent was told of it last, with its title and address.
    known: (String, String),
    acting: Option<Acting>,
    user_clicked: Option<Instant>,
    /// The requests that began since the last action and are not over.
    requests: HashSet<u64>,
    downloads: bool,
    logs: VecDeque<String>,
    /// How many of the last logs no agent has read.
    unread: usize,
    /// What went wrong since an agent was answered last.
    troubles: Vec<String>,
    /// Where on the page an agent did something last, and when.
    touched: Option<(Bounds<Pixels>, Instant)>,
    /// Lets the page rest again when no agent uses it for a while.
    rests: Option<Task<()>>,
}

/// An action that goes on.
#[derive(Default)]
struct Acting {
    /// What the agent answers to dialogs.
    dialog: Option<String>,
    /// What happened besides what is on the page.
    happened: Vec<String>,
    got_files: bool,
}

impl Agents {
    /// Whether an agent acts now, so that what the page does is not the user's doing.
    pub fn is_acting(&self) -> bool {
        self.acting.is_some()
    }

    /// Whether a dialog is an agent's to answer: that one acts, and the user has not just clicked in the page, as what
    /// they are asked then is about that.
    pub fn may_answer(&self) -> bool {
        self.is_acting() && self.user_clicked.is_none_or(|at| at.elapsed() > ANSWERS_FOR_A_CLICK)
    }

    /// The user clicked in the page.
    pub fn user_clicked(&mut self) {
        self.user_clicked = Some(Instant::now());
    }

    /// Whether an agent used the page a moment ago.
    pub fn is_used(&self) -> bool {
        self.rests.is_some()
    }

    pub fn happened(&mut self, what: String) {
        if let Some(acting) = &mut self.acting {
            acting.happened.push(what);
        }
    }

    /// What an agent has just used of the page, and how strongly that is still lit.
    pub fn touched(&mut self) -> Option<(Bounds<Pixels>, f32)> {
        let (at, since) = self.touched?;
        let gone = since.elapsed().as_secs_f32() / motion::TOUCH.as_secs_f32();
        if gone >= 1.0 {
            self.touched = None;
        }
        self.touched.map(|_| (at, 1.0 - gone * gone))
    }

    /// Answers a dialog as the agent that acts said.
    pub fn answer(&mut self, dialog: Dialog) {
        let wanted = self.acting.as_ref().and_then(|acting| acting.dialog.clone()).unwrap_or_else(|| "yes".into());
        let (says, message) = (wanted != "no", dialog.message.clone());
        let (answer, told) = match &dialog.kind {
            Asks::Alert => (None, format!("The page said \"{message}\" in a dialog, which is closed again")),
            Asks::Confirm => {
                let answer = if says { "yes" } else { "no; without `dialog` it is yes" };
                (says.then(String::new), format!("The page asked \"{message}\" and was told {answer}"))
            }
            Asks::Text(proposed) => {
                let answer = says.then(|| if wanted == "yes" { proposed.clone() } else { wanted });
                let told = answer.as_ref().map_or("nothing".into(), |answer| format!("\"{answer}\""));
                (answer, format!("The page asked \"{message}\" and was told {told}"))
            }
        };
        dialog.answer(answer);
        self.happened(told);
    }

    pub fn wanted_files(&mut self, got: bool) {
        if let Some(acting) = &mut self.acting {
            acting.got_files = got;
        }
        if !got {
            self.happened("The page asked for files and got none; `upload` gives it some".into());
        }
    }

    /// Whether a file is on its way, which an action is not over without.
    pub fn downloads(&mut self, goes_on: bool) {
        self.downloads = goes_on;
    }

    pub fn requested(&mut self, id: u64) {
        self.requests.insert(id);
    }

    pub fn done(&mut self, id: u64, trouble: Option<String>) {
        self.requests.remove(&id);
        if let Some(trouble) = trouble {
            self.log(format!("request failed: {trouble}"));
        }
    }

    pub fn log(&mut self, line: String) {
        if line.starts_with("error: ") || line.starts_with("request failed: ") {
            self.troubles.push(line.lines().next().unwrap_or_default().chars().take(300).collect());
        }
        self.logs.push_back(line);
        self.unread = (self.unread + 1).min(LOGS);
        self.logs.drain(..self.logs.len().saturating_sub(LOGS));
    }

    fn read_logs(&mut self) -> String {
        let unread: Vec<&str> = self.logs.iter().rev().take(self.unread).map(String::as_str).collect();
        let lines: Vec<&str> = unread.into_iter().rev().collect();
        self.unread = 0;
        if lines.is_empty() { "Nothing new in the console, and no request failed".into() } else { lines.join("\n") }
    }

    /// What went wrong since this was last asked, as much as one reads beside something else.
    fn troubles(&mut self) -> Option<String> {
        const TOLD: usize = 5;
        let mut troubles = std::mem::take(&mut self.troubles);
        let more = troubles.len().saturating_sub(TOLD);
        troubles.truncate(TOLD);
        if more > 0 {
            troubles.push(format!("and {more} more in `logs`"));
        }
        (!troubles.is_empty()).then(|| troubles.join("\n"))
    }
}

impl BrowserPane {
    /// Does what an agent asks of the page.
    pub fn answer(
        &mut self,
        action: Browse,
        dialog: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Value, String>> {
        let turn = self.agents.turn.clone();
        cx.spawn(async move |browser, cx| {
            let mut visit = Visit { browser, cx };
            visit.with(|browser, cx| browser.wake(cx))?;
            // Before its turn, as what the page is to say may take another action.
            if let Browse::Look { until: Some(words), .. } = &action {
                visit.says(words).await?;
            }
            let _turn = turn.lock().await;
            visit.with(|browser, cx| browser.wake(cx))?;
            visit.answer(action, dialog).await
        })
    }

    /// Has the page go on for an agent, whether or not anyone sees it, until none has used it for a while.
    fn wake(&mut self, cx: &mut Context<Self>) {
        self.agents.rests = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STAYS_AWAKE).await;
            let _ = this.update(cx, |this, cx| {
                this.agents.rests = None;
                this.place(cx);
            });
        }));
        if let (Some(listener), Some(page)) = (&mut self.listener, &self.page) {
            listener.hear_console(page.read(cx).raw());
        }
        self.place(cx);
    }
}

/// One use of the page by an agent.
struct Visit<'a> {
    browser: WeakEntity<BrowserPane>,
    cx: &'a mut AsyncApp,
}

impl Visit<'_> {
    fn with<T>(&mut self, act: impl FnOnce(&mut BrowserPane, &mut Context<BrowserPane>) -> T) -> Result<T, String> {
        self.browser.update(self.cx, act).map_err(|_| "the browser pane was closed".into())
    }

    fn on_page<T>(&mut self, act: impl FnOnce(&Page) -> T) -> Result<T, String> {
        let done = self.with(|browser, cx| browser.page.as_ref().map(|page| act(page.read(cx).raw())))?;
        done.ok_or_else(|| "the browser did not start".into())
    }

    async fn pause(&self, time: Duration) {
        self.cx.background_executor().timer(time).await;
    }

    /// Runs the body of a function in the page.
    async fn run(&mut self, body: &str, world: World, within: Duration) -> Result<String, String> {
        let (tell, told) = flume::bounded(1);
        self.on_page(|page| page::run(page, body, world, move |answer| drop(tell.try_send(answer))))?;
        let late = self.cx.background_executor().timer(within);
        futures::select_biased! {
            answer = told.recv_async().fuse() => answer.unwrap_or_else(|_| Err("the page went away".into())),
            () = late.fuse() => Err(format!("the page does not answer after {} s", within.as_secs())),
        }
    }

    /// Asks the script that reads pages.
    async fn call(&mut self, call: &str) -> Result<Value, String> {
        let body = format!("{SCRIPT}\nreturn JSON.stringify((await casterm.{call}) ?? null)");
        let answer = self.run(&body, World::Casterm, ANSWERS_WITHIN).await;
        // What it throws are sentences.
        let answer = answer.map_err(|error| error.trim_start_matches("Error: ").to_owned())?;
        let answer: Value = serde_json::from_str(&answer).map_err(|error| error.to_string())?;
        if let Some(used) = bounds_of(&answer) {
            self.with(|browser, cx| {
                browser.agents.touched = Some((used, Instant::now()));
                cx.notify();
            })?;
        }
        Ok(answer)
    }

    /// Waits until the page has loaded; one that never ends loading is taken as it is.
    async fn loaded(&mut self) -> Result<(), String> {
        let until = Instant::now() + LOADS_WITHIN;
        while self.with(|browser, _| browser.loading)? && Instant::now() < until {
            self.pause(LOOKS).await;
        }
        Ok(())
    }

    /// Whether there is a page, and why there is none.
    fn is_there(&mut self) -> Result<(), String> {
        match self.with(|browser, _| browser.unreachable.clone().map(|why| (browser.url.clone(), why)))? {
            Some((url, why)) => Err(format!("{url} does not load: {why} `reload` tries again.")),
            None => Ok(()),
        }
    }

    /// Waits until what an action started is over.
    async fn settled(&mut self) -> Result<(), String> {
        let until = Instant::now() + SETTLES_WITHIN;
        while Instant::now() < until {
            self.pause(LOOKS).await;
            if self.with(|browser, _| browser.loading)? {
                self.loaded().await?;
            } else if self.with(|browser, _| browser.agents.requests.is_empty() && !browser.agents.downloads)?
                && self.call("rests()").await.is_ok_and(|rests| rests.as_f64() > Some(RESTS))
            {
                break;
            }
        }
        Ok(())
    }

    async fn answer(&mut self, action: Browse, dialog: Option<String>) -> Result<Value, String> {
        if !matches!(action, Browse::Open { .. }) {
            if self.with(|browser, _| browser.url == BLANK)? {
                return Err("the browser pane shows no page yet; `open` goes to one".into());
            }
            self.loaded().await?;
        }
        if !matches!(action, Browse::Open { .. } | Browse::Reload | Browse::Logs) {
            self.is_there()?;
        }
        match &action {
            Browse::Look { r#ref, find, .. } => return self.look(r#ref.as_deref(), find.as_deref()).await,
            Browse::Screenshot { r#ref } => return self.picture(r#ref.as_deref()).await,
            Browse::Logs => return Ok(json!({ "text": self.with(|browser, _| browser.agents.read_logs())? })),
            _ => {}
        }
        // What an agent clicks may want files, and must not open the system's dialog for them.
        let files = if let Browse::Upload { files, .. } = &action { files.clone() } else { Vec::new() };
        self.with(|browser, _| {
            browser.agents.acting = Some(Acting { dialog, ..Acting::default() });
            browser.agents.requests.clear();
            if let Some(listener) = &browser.listener {
                listener.offer(Some(files));
            }
        })?;
        self.on_page(|page| page::focus_stays(page, true))?;
        let done = self.act(&action).await;
        let settled = if done.is_ok() { self.settled().await } else { Ok(()) };
        self.on_page(|page| page::focus_stays(page, false))?;
        let acting = self.with(|browser, _| {
            if let Some(listener) = &browser.listener {
                listener.offer(None);
            }
            browser.agents.acting.take().unwrap_or_default()
        })?;
        let said = match (done, &action) {
            (Err(error), _) => {
                let troubles = self.with(|browser, _| browser.agents.troubles())?;
                return Err([vec![error], acting.happened, Vec::from_iter(troubles)].concat().join("\n"));
            }
            (Ok(_), Browse::Upload { .. }) if !acting.got_files => {
                return Err("nothing on the page asked for files; name the field or the button that does".into());
            }
            (Ok(said), _) => said,
        };
        settled?;
        self.told(said, acting.happened).await
    }

    /// Does an action, which answers with a value where it is about one.
    async fn act(&mut self, action: &Browse) -> Result<Option<String>, String> {
        match action {
            Browse::Open { address } => {
                self.with(|browser, cx| browser.load(&super::address_of(address), cx))?;
                self.loaded().await?;
                self.is_there()?;
            }
            Browse::Back => self.on_page(Page::go_back)?.map_err(|error| error.to_string())?,
            Browse::Forward => self.on_page(Page::go_forward)?.map_err(|error| error.to_string())?,
            Browse::Reload => {
                self.with(BrowserPane::reload)?;
                self.pause(LOOKS).await;
                self.loaded().await?;
                self.is_there()?;
            }
            Browse::Click { r#ref, right: true, .. } => {
                let presses = ["pointerdown", "mousedown", "pointerup", "mouseup", "contextmenu"];
                self.call(&format!("point({}, {})", json!(r#ref), json!(presses))).await?;
            }
            Browse::Click { r#ref, double, .. } => self.click(r#ref, if *double { 2 } else { 1 }).await?,
            Browse::Hover { r#ref } => {
                let at = self.ready(r#ref).await?.0;
                if !self.on_page(|page| input::hover(page, at))? {
                    let moves = ["pointerover", "pointerenter", "mouseover", "mouseenter", "pointermove", "mousemove"];
                    self.call(&format!("point({}, {})", json!(r#ref), json!(moves))).await?;
                    let note =
                        "Casterm is not in front, so the page's scripts were told of the pointer, and its styles not";
                    self.with(|browser, _| browser.agents.happened(note.into()))?;
                }
            }
            Browse::Type { r#ref, text, submit } => {
                self.call(&format!("fill({}, {})", json!(r#ref), json!(text))).await?;
                if *submit {
                    self.on_page(|page| input::press(page, "Enter"))??;
                }
            }
            Browse::Press { key, r#ref } => {
                if let Some(within) = r#ref {
                    self.call(&format!("find({}).focus()", json!(within))).await?;
                }
                self.press(key).await?;
            }
            Browse::Select { r#ref, options } => {
                self.call(&format!("choose({}, {})", json!(r#ref), json!(options))).await?;
            }
            Browse::Check { r#ref, off } => {
                let checked = format!("isChecked({})", json!(r#ref));
                if self.call(&checked).await? == *off {
                    self.click(r#ref, 1).await?;
                    self.pause(LOOKS).await;
                    if self.call(&checked).await? == *off {
                        return Err(format!("{} does not change as it is clicked", r#ref));
                    }
                }
            }
            Browse::Scroll { to } => drop(self.call(&format!("scroll({})", json!(to))).await?),
            Browse::Resize { size } => {
                let size = size_of(size)?;
                self.with(|browser, cx| browser.resize(size, cx))?;
            }
            Browse::Drag { r#ref, to } => self.drag(r#ref, to).await?,
            Browse::Upload { r#ref, files } => {
                if let Some(missing) = files.iter().find(|file| !file.is_file()) {
                    return Err(format!("there is no file {}", missing.display()));
                }
                let at = self.ready(r#ref).await?.0;
                self.press_mouse(at, 1)?;
            }
            Browse::Eval { script } => return self.evaluate(script).await.map(Some),
            Browse::Look { .. } | Browse::Screenshot { .. } | Browse::Logs => {}
        }
        Ok(None)
    }

    /// Where an element is once it can be clicked, and what it is.
    async fn ready(&mut self, reference: &str) -> Result<(Place, Value), String> {
        let ready = self.call(&format!("ready({})", json!(reference))).await?;
        let at = serde_json::from_value(ready["at"].clone()).map_err(|error| error.to_string())?;
        Ok((at, ready))
    }

    async fn click(&mut self, reference: &str, times: isize) -> Result<(), String> {
        let (at, element) = self.ready(reference).await?;
        // The system would open its own menu or dialog over the user's window for these.
        if element["tag"] == "SELECT" {
            return Err(format!("{reference} is a list; `select` chooses from it"));
        }
        if element["type"] == "file" {
            return Err(format!("{reference} takes files; `upload` gives it some"));
        }
        if element["isChosen"] == true {
            return Err(format!("{reference} opens a dialog of the system; `type` sets it, such as to 2027-01-31"));
        }
        self.press_mouse(at, times)?;
        // The page may move as it is pressed, as when a menu closes over it, and then what is there now is clicked.
        self.pause(LOOKS).await;
        if self.call(&format!("missed({})", json!(reference))).await.is_ok_and(|missed| missed == true) {
            let at = self.ready(reference).await?.0;
            self.press_mouse(at, times)?;
        }
        Ok(())
    }

    fn press_mouse(&mut self, at: Place, times: isize) -> Result<(), String> {
        self.on_page(|page| {
            for click in 1..=times {
                input::mouse(page, Mouse::Down, at, click);
                input::mouse(page, Mouse::Up, at, click);
            }
        })
    }

    async fn press(&mut self, key: &str) -> Result<(), String> {
        // These open the system's own menu, which stops the whole window until the user closes it.
        const OPENS: [&str; 4] = ["Space", "ArrowUp", "ArrowDown", "Enter"];
        if OPENS.iter().any(|it| it.eq_ignore_ascii_case(key)) && self.call("isOnList()").await? == true {
            return Err("a list has the page's focus; `select` chooses from it".into());
        }
        // What the menu bar does with these for the user, pages leave to it.
        let edits = match key.to_lowercase().replace("command", "meta").replace("cmd", "meta").as_str() {
            "meta+a" => Some(('a', false, "selectAll")),
            "meta+z" => Some(('z', false, "undo")),
            "meta+shift+z" | "shift+meta+z" => Some(('z', true, "redo")),
            _ => None,
        };
        match edits {
            Some((key, shift, command)) => self
                .on_page(|page| page.evaluate_script(&super::edit(key, shift, command)))?
                .map_err(|it| it.to_string()),
            None => self.on_page(|page| input::press(page, key))?,
        }
    }

    async fn drag(&mut self, from: &str, to: &str) -> Result<(), String> {
        const STEPS: u32 = 12;
        let (start, element) = self.ready(from).await?;
        // The system would carry what the browser itself drags on the user's pointer.
        if element["draggable"] == true {
            return self.call(&format!("drop({}, {})", json!(from), json!(to))).await.map(drop);
        }
        let end = self.call(&format!("middle({})", json!(to))).await?;
        let end: Place = serde_json::from_value(end).map_err(|error| error.to_string())?;
        self.on_page(|page| input::mouse(page, Mouse::Down, start, 1))?;
        for step in 1..=STEPS {
            let share = f64::from(step) / f64::from(STEPS);
            let at = [start[0] + (end[0] - start[0]) * share, start[1] + (end[1] - start[1]) * share];
            self.on_page(|page| input::mouse(page, Mouse::Drag, at, 1))?;
            self.pause(Duration::from_millis(16)).await;
        }
        self.on_page(|page| input::mouse(page, Mouse::Up, end, 1))
    }

    /// The value of an expression, or else of statements, as JSON or in words.
    async fn evaluate(&mut self, script: &str) -> Result<String, String> {
        const SHOWN: &str = "(value) => {
          if (typeof value === 'string') return value;
          if (value instanceof Node) return value.outerHTML ?? value.textContent;
          try { return JSON.stringify(value, null, 1) ?? String(value) } catch { return String(value) }
        }";
        // What it throws is told as a value, so only a script that cannot be read fails here, and none runs twice.
        let run = |inner: String| {
            format!("try {{ return 'ok' + ({SHOWN})(await {inner}) }} catch (error) {{ return 'no' + error }}")
        };
        let expression = script.trim().trim_end_matches(';');
        let source = json!(format!("return ({expression}\n)"));
        // Read before it is run, since the page is told of what cannot be read in it. A page may forbid this.
        let read = format!(
            "try {{ (async () => {{}}).constructor({source}) }} catch (error) {{ return error.name }} return ''"
        );
        let is_expression = self.run(&read, World::Casterm, ANSWERS_WITHIN).await.as_deref() != Ok("SyntaxError");
        let body = |is_expression: bool| {
            run(if is_expression { format!("({expression}\n)") } else { format!("(async () => {{ {script}\n }})()") })
        };
        let mut answer = self.run(&body(is_expression), World::Page, EVALUATES_WITHIN).await;
        if is_expression && answer.as_ref().is_err_and(|error| error.starts_with("SyntaxError")) {
            answer = self.run(&body(false), World::Page, EVALUATES_WITHIN).await;
        }
        let answer = answer?;
        if answer == "okundefined" && !is_expression {
            return Ok("undefined, as statements only give what they `return`".into());
        }
        match answer.split_at_checked(2) {
            Some(("ok", value)) => Ok(outline::cut(value, WHOLE)),
            Some((_, error)) => Err(error.to_owned()),
            None => Err("the script gives nothing one could tell".into()),
        }
    }

    /// Waits until the page says some words.
    async fn says(&mut self, words: &str) -> Result<(), String> {
        let deadline = Instant::now() + SAYS_WITHIN;
        loop {
            self.loaded().await?;
            self.is_there()?;
            // A page that is just being left cannot be asked.
            if self.call(&format!("says({})", json!(words))).await.is_ok_and(|says| says == true) {
                return Ok(());
            }
            if Instant::now() > deadline {
                let seconds = SAYS_WITHIN.as_secs();
                return Err(format!("the page does not say \"{words}\" after {seconds} s; `look` shows what it does"));
            }
            self.pause(LOOKS * 4).await;
        }
    }

    async fn look(&mut self, within: Option<&str>, find: Option<&str>) -> Result<Value, String> {
        let seen = self.call(&format!("look({})", json!(within))).await?;
        let page = seen["page"].as_str().unwrap_or_default();
        if within.is_none() {
            self.with(|browser, _| browser.agents.known = (page.to_owned(), head(&seen)))?;
        }
        let shown = match find {
            Some(words) => outline::find(page, words).ok_or_else(|| format!("nothing on the page has \"{words}\""))?,
            None => page.to_owned(),
        };
        self.said(&seen, vec![head(&seen)], &outline::cut(&shown, WHOLE))
    }

    /// What the page is like after an action.
    async fn told(&mut self, value: Option<String>, happened: Vec<String>) -> Result<Value, String> {
        let seen = match self.call("look()").await {
            Ok(seen) => seen,
            // It went to another page this very moment.
            Err(_) => {
                self.settled().await?;
                self.call("look()").await?
            }
        };
        let page = seen["page"].as_str().unwrap_or_default();
        let now = (page.to_owned(), head(&seen));
        let known = self.with(|browser, _| std::mem::replace(&mut browser.agents.known, now.clone()))?;
        let change = match outline::change(&known.0, page) {
            // A script is asked for its value.
            Change::Nothing if value.is_some() => String::new(),
            Change::Nothing => match page.lines().find(|line| line.contains(" [focused]")) {
                Some(focused) if !known.0.contains(focused) => {
                    format!("Only the focus moved, to {}", &focused.trim()[2..])
                }
                _ => "Nothing on the page changed.".into(),
            },
            Change::Some(change) => outline::cut(&change, BESIDE),
            Change::Most => outline::cut(page, BESIDE),
        };
        let moved = (known.1 != now.1).then_some(now.1);
        self.said(&seen, value.into_iter().chain(moved).chain(happened).collect(), &change)
    }

    /// An answer: what comes first, what went wrong, and then the page.
    fn said(&mut self, seen: &Value, mut parts: Vec<String>, page: &str) -> Result<Value, String> {
        parts.extend(self.with(|browser, _| browser.agents.troubles())?);
        parts.extend(Some(page.to_owned()).filter(|page| !page.is_empty()));
        Ok(json!({ "text": parts.join("\n\n"), "url": seen["url"], "title": seen["title"] }))
    }

    /// Takes a picture of the page as it is in view, and answers with its file.
    async fn picture(&mut self, of: Option<&str>) -> Result<Value, String> {
        let part = match of {
            Some(of) => {
                let part = self.call(&format!("box({})", json!(of))).await?;
                Some(["x", "y", "width", "height"].map(|side| part[side].as_f64().unwrap_or_default()))
            }
            None => None,
        };
        if part.is_some() {
            // It may have been scrolled to.
            self.pause(LOOKS * 2).await;
        }
        let (tell, taken) = flume::bounded(1);
        self.with(|browser, cx| {
            let Some(page) = &browser.page else { return };
            let page = page.read(cx);
            let width = part.map_or(f64::from(page.bounds().size.width), |[_, _, width, _]| width);
            page::picture(page.raw(), part, width.clamp(1.0, WIDEST), move |image| drop(tell.try_send(image)));
        })?;
        let late = self.cx.background_executor().timer(ANSWERS_WITHIN);
        let image = futures::select_biased! {
            image = taken.recv_async().fuse() => image.map_err(|_| "the page gives no picture".to_owned())?,
            () = late.fuse() => return Err("the page gives no picture".into()),
        };
        let pane = self.with(|browser, _| browser.pane)?;
        let saved = self.cx.background_spawn(async move { save(&image, pane) }).await?;
        Ok(json!({ "text": saved, "image": saved }))
    }
}

/// The place of an element, which is in the answer of whatever uses one.
fn bounds_of(answer: &Value) -> Option<Bounds<Pixels>> {
    let side = |name: &str| answer[name].as_f64().map(|length| px(length as f32));
    Some(Bounds { origin: point(side("x")?, side("y")?), size: size(side("width")?, side("height")?) })
}

/// A page's title and address.
fn head(seen: &Value) -> String {
    let word = |what: &str| seen[what].as_str().unwrap_or_default().to_owned();
    format!("{}\n{}", word("title"), word("url")).trim_start().to_owned()
}

/// Writes a picture beside those before it, of which only the latest stay.
fn save(image: &[u8], pane: PaneId) -> Result<String, String> {
    const KEPT: usize = 40;
    let image = image::load_from_memory(image).map_err(|error| error.to_string())?;
    let folder = paths::home().join("pictures");
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let mut before: Vec<_> = std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|it| it.path()).collect();
    before.sort_by_key(|file| file.metadata().and_then(|it| it.modified()).ok());
    for old in before.iter().rev().skip(KEPT) {
        let _ = std::fs::remove_file(old);
    }
    let time = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis();
    let file = folder.join(format!("page-{pane}-{time}.png"));
    image.into_rgb8().save(&file).map_err(|error| error.to_string())?;
    Ok(file.to_string_lossy().into_owned())
}

/// A size such as `390x844`, or none for the pane's own.
fn size_of(size: &str) -> Result<Option<Size<Pixels>>, String> {
    const LARGEST: f32 = 4096.0;
    if size == "pane" {
        return Ok(None);
    }
    let sides = size.split_once('x').and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)));
    let sides = sides.filter(|(width, height)| (1.0..=LARGEST).contains(width) && (1.0..=LARGEST).contains(height));
    let (width, height): (f32, f32) =
        sides.ok_or_else(|| format!("\"{size}\" is no size; say one such as 390x844, or `pane` for the pane's own"))?;
    Ok(Some(gpui_kit::size(px(width), px(height))))
}

/// Opens an address a page wants in a new window as its links open for the user, who stays where they are.
pub fn open_beside(pane: PaneId, target: String, cx: &mut Context<BrowserPane>) {
    let open = Request::Open { target: target.clone(), line: None, pane: Some(pane), cwd: None, background: true };
    let opened = ask(open, cx);
    cx.spawn(async move |this, cx| {
        let opened = opened.await;
        let _ = this.update(cx, |this, _| {
            this.agents.happened(match opened.as_ref().ok().and_then(|it| it["pane"].as_u64()) {
                Some(pane) => format!("The page opened {target} in another pane, which `pane` {pane} uses"),
                None => format!("The page wanted to open {target} in a new window"),
            });
        });
    })
    .detach();
}
