//! What a pane shows. Each kind is a view of its own; the window knows only what is here.

mod board;
pub mod browser;
mod canvas;
mod code;
mod debugger;
pub mod editor;
mod git;
mod inline;
mod notes;
mod page;
mod patch;
mod proposal;
mod review;
pub mod terminal;

use std::cell::Cell;
use std::rc::Rc;

use casterm_git::{Repo, Review};
use casterm_proto::request::Kind;
use casterm_proto::{Pane, PaneContent};
use gpui_kit::assets::IconName;
use gpui_kit::*;

use crate::window::commands::*;
use crate::window::theme::{ActiveTones, Fall};

/// What is opened by name, or by its letter after ⌘O.
pub struct Tool {
    /// The kind of its pane; none for the files, which are in a sidebar.
    pub kind: Option<Kind>,
    pub name: &'static str,
    pub icon: IconName,
    pub letter: char,
    /// Opens it, goes to the one the session has, or closes it.
    pub command: fn() -> Box<dyn Action>,
}

pub const TOOLS: [Tool; 9] = [
    Tool {
        kind: Some(Kind::Terminal),
        name: "Terminal",
        icon: IconName::SquareTerminal,
        letter: 't',
        command: || Box::new(SplitRight),
    },
    Tool { kind: None, name: "Files", icon: IconName::Folder, letter: 'f', command: || Box::new(ToggleFiles) },
    Tool { kind: Some(Kind::Git), name: "Git", icon: IconName::GitBranch, letter: 'g', command: || Box::new(OpenGit) },
    Tool {
        kind: Some(Kind::Review),
        name: "Review",
        icon: IconName::FileDiff,
        letter: 'r',
        command: || Box::new(OpenReview),
    },
    Tool {
        kind: Some(Kind::Board),
        name: "Board",
        icon: IconName::SquareKanban,
        letter: 'b',
        command: || Box::new(OpenBoard),
    },
    Tool {
        kind: Some(Kind::Notes),
        name: "Notes",
        icon: IconName::NotebookPen,
        letter: 'n',
        command: || Box::new(OpenNotes),
    },
    Tool {
        kind: Some(Kind::Canvas),
        name: "Canvas",
        icon: IconName::PencilRuler,
        letter: 'c',
        command: || Box::new(OpenCanvas),
    },
    Tool {
        kind: Some(Kind::Browser),
        name: "Browser",
        icon: IconName::Globe,
        letter: 'w',
        command: || Box::new(OpenBrowser),
    },
    Tool {
        kind: Some(Kind::Debug),
        name: "Debugger",
        icon: IconName::Bug,
        letter: 'd',
        command: || Box::new(OpenDebugger),
    },
];

pub fn icon(content: &PaneContent) -> IconName {
    if content.run().is_some() {
        return IconName::Play;
    }
    match content.kind() {
        Kind::Proposal => IconName::FilePen,
        kind => tool_of(kind).map_or(IconName::FileCode, |tool| tool.icon),
    }
}

fn tool_of(kind: Kind) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.kind == Some(kind))
}

/// What a pane without an agent is called: a tool by its name, and anything else by what it shows.
pub fn name(pane: &Pane) -> SharedString {
    match pane.content.kind() {
        kind @ (Kind::Git | Kind::Board | Kind::Notes | Kind::Debug) => tool_of(kind).map(|tool| tool.name.into()),
        _ => None,
    }
    .unwrap_or_else(|| pane.title.clone().into())
}

/// How far a pane lies in the light, as whoever draws it says, for what has to look like the pane itself. As that
/// changes, so does how much of the pane shows, for which it is drawn again.
#[derive(Clone, Default)]
pub struct InLight(Rc<Cell<f32>>);

impl InLight {
    pub fn set(&self, share: f32) {
        self.0.set(share);
    }

    /// The pane's surface below its header and bar.
    pub fn surface(&self, cx: &App) -> Background {
        const FROM: f32 = 0.1;
        let (tones, lit) = (cx.tones(), self.0.get());
        let above = tones.shade.above.blend(tones.lit.above.opacity(lit));
        let below = tones.shade.below.blend(tones.lit.below.opacity(lit));
        Fall { above: above.blend(below.opacity(FROM)), below }.paint()
    }
}

/// What the user has in a pane that only its view knows, for the window that shows the pane next.
pub enum Left {
    Editor(editor::Left),
    Commit(git::Draft),
    Reverted(Vec<review::Done>),
}

type Shows = Rc<dyn Fn(&PaneContent, &mut Window, &mut App)>;

/// A pane's view, whatever its kind.
#[derive(Clone)]
pub struct PaneView {
    pub view: AnyView,
    pub focus: FocusHandle,
    pub light: InLight,
    /// Takes over other content of the same kind, such as another file.
    show: Option<Shows>,
    content: PaneContent,
}

impl PaneView {
    /// A view of a pane, with what the user had in its last one.
    pub fn new(pane: &Pane, left: Option<Left>, window: &mut Window, cx: &mut App) -> Self {
        let (id, content) = (pane.id, pane.content.clone());
        let project = || casterm_git::checkout(&pane.cwd).unwrap_or_else(|| pane.cwd.clone());
        match &pane.content {
            PaneContent::Terminal { .. } => {
                Self::of(cx.new(|cx| terminal::TerminalView::new(id, window, cx)), content, cx)
            }
            PaneContent::Git => {
                let draft = if let Some(Left::Commit(draft)) = left { draft } else { git::Draft::default() };
                let light = InLight::default();
                let git = cx.new(|cx| git::GitPane::new(id, project(), draft, light.clone(), window, cx));
                Self { light, ..Self::of(git, content, cx) }
            }
            PaneContent::Notes { path } => {
                Self::of(cx.new(|cx| notes::NotesPane::new(path.clone(), window, cx)), content, cx)
            }
            PaneContent::Board { path } => Self::of(cx.new(|cx| board::BoardPane::new(path.clone(), cx)), content, cx),
            PaneContent::Canvas { path } => {
                Self::of(cx.new(|cx| canvas::CanvasPane::new(id, path.clone(), cx)), content, cx)
            }
            PaneContent::Review { base, to, .. } => {
                let review = Review { repo: Repo { root: project() }, base: base.clone(), to: to.clone() };
                let reverted = if let Some(Left::Reverted(reverted)) = left { reverted } else { Vec::new() };
                let light = InLight::default();
                let review = cx.new(|cx| review::ReviewPane::new(id, review, reverted, light.clone(), window, cx));
                Self { light, ..Self::of(review, content, cx) }
            }
            PaneContent::Proposal { path, text } => {
                let (path, text, root) = (path.clone(), text.clone(), project());
                Self::of(cx.new(|cx| proposal::ProposalPane::new(id, path, text, root, window, cx)), content, cx)
            }
            PaneContent::Debug => Self::of(cx.new(|cx| debugger::DebuggerPane::new(id, window, cx)), content, cx),
            PaneContent::Editor { path } => {
                let left = if let Some(Left::Editor(left)) = left { left } else { editor::Left::default() };
                let editor = cx.new(|cx| editor::EditorPane::new(id, path, left, window, cx));
                Self::of(editor.clone(), content, cx).showing(move |content, window, cx| {
                    if let PaneContent::Editor { path } = content {
                        editor.update(cx, |editor, cx| editor.taken_to(path, window, cx));
                    }
                })
            }
            PaneContent::Browser { url } => {
                let browser = cx.new(|cx| browser::BrowserPane::new(id, url.clone(), window, cx));
                Self::of(browser.clone(), content, cx).showing(move |content, _, cx| {
                    if let PaneContent::Browser { url } = content {
                        browser.update(cx, |browser, cx| browser.go(url, cx));
                    }
                })
            }
        }
    }

    fn of<V: Render + Focusable>(view: Entity<V>, content: PaneContent, cx: &App) -> Self {
        Self { focus: view.focus_handle(cx), light: InLight::default(), view: view.into(), show: None, content }
    }

    fn showing(self, show: impl Fn(&PaneContent, &mut Window, &mut App) + 'static) -> Self {
        Self { show: Some(Rc::new(show)), ..self }
    }

    /// The view as the kind of pane it is, or `None` when it is another.
    pub fn as_a<V: 'static>(&self) -> Option<Entity<V>> {
        self.view.clone().downcast().ok()
    }

    /// Keeps what the user was writing here, and gives up what only this view has for the pane's next one.
    pub fn leave(&self, cx: &mut App) -> Option<Left> {
        if let Some(editor) = self.as_a::<editor::EditorPane>() {
            return Some(Left::Editor(editor.update(cx, |editor, cx| editor.leave(cx))));
        }
        if let Some(git) = self.as_a::<git::GitPane>() {
            return git.read(cx).draft(cx).map(Left::Commit);
        }
        if let Some(review) = self.as_a::<review::ReviewPane>() {
            let reverted = review.update(cx, |review, _| review.leave());
            return (!reverted.is_empty()).then_some(Left::Reverted(reverted));
        }
        if let Some(board) = self.as_a::<board::BoardPane>() {
            board.update(cx, |board, cx| board.finish(cx));
        } else if let Some(canvas) = self.as_a::<canvas::CanvasPane>() {
            canvas.update(cx, |canvas, cx| canvas.finish_writing(cx));
        }
        None
    }

    /// Brings the view to what the pane shows now.
    pub fn update(&mut self, pane: &Pane, window: &mut Window, cx: &mut App) {
        if self.content == pane.content {
            return;
        }
        match &self.show {
            Some(show) => {
                show.clone()(&pane.content, window, cx);
                self.content = pane.content.clone();
            }
            None => *self = Self::new(pane, None, window, cx),
        }
    }
}
