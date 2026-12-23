//! What a pane shows. Each kind is a view of its own; the window knows only this.

pub mod board;
pub mod browser;
pub mod canvas;
pub mod debugger;
pub mod editor;
pub mod files;
pub mod git;
pub mod notes;
pub mod terminal;

use casterm_proto::{Pane, PaneContent};
use gpui_kit::assets::IconName;
use gpui_kit::*;

use crate::window::hub::Hub;

type Shows = std::rc::Rc<dyn Fn(&PaneContent, &mut Window, &mut App)>;

/// A pane's view, whatever its kind.
#[derive(Clone)]
pub struct PaneView {
    pub view: AnyView,
    pub focus: FocusHandle,
    /// The view again when it is a browser, which agents ask and which is hidden with its tab.
    pub browser: Option<Entity<browser::BrowserPane>>,
    /// Takes over other content of the same kind, such as another file.
    show: Option<Shows>,
    content: PaneContent,
}

impl PaneView {
    pub fn new(pane: &Pane, hub: &Entity<Hub>, window: &mut Window, cx: &mut App) -> Self {
        let content = pane.content.clone();
        match &content {
            PaneContent::Terminal { .. } => {
                let view = cx.new(|cx| terminal::TerminalView::new(pane.id, hub.clone(), window, cx));
                Self::of(view, content, cx)
            }
            PaneContent::Editor { path } => {
                let view = cx.new(|cx| editor::EditorPane::new(pane.id, path, hub.clone(), window, cx));
                let shown = view.clone();
                Self::of(view, content, cx).showing(move |content, window, cx| {
                    if let PaneContent::Editor { path } = content {
                        shown.update(cx, |editor, cx| editor.show(path, window, cx));
                    }
                })
            }
            PaneContent::Files => {
                let root = casterm_git::checkout(&pane.cwd).unwrap_or_else(|| pane.cwd.clone());
                let view = cx.new(|cx| files::FilesPane::new(pane.id, root, hub.clone(), cx));
                Self::of(view, content, cx)
            }
            PaneContent::Git => {
                let root = casterm_git::checkout(&pane.cwd).unwrap_or_else(|| pane.cwd.clone());
                let view = cx.new(|cx| git::GitPane::new(root, hub.clone(), window, cx));
                Self::of(view, content, cx)
            }
            PaneContent::Notes { path } => {
                let view = cx.new(|cx| notes::NotesPane::new(path.clone(), window, cx));
                Self::of(view, content, cx)
            }
            PaneContent::Board { path } => {
                let view = cx.new(|cx| board::BoardPane::new(path.clone(), hub.clone(), cx));
                Self::of(view, content, cx)
            }
            PaneContent::Canvas { path } => {
                let view = cx.new(|cx| canvas::CanvasPane::new(pane.id, path.clone(), hub.clone(), cx));
                Self::of(view, content, cx)
            }
            PaneContent::Debug => {
                let view = cx.new(|cx| debugger::DebuggerPane::new(pane.id, hub.clone(), window, cx));
                Self::of(view, content, cx)
            }
            PaneContent::Browser { url } => {
                let view = cx.new(|cx| browser::BrowserPane::new(pane.id, url.clone(), hub.clone(), window, cx));
                let shown = view.clone();
                let mut pane = Self::of(view.clone(), content, cx).showing(move |content, _, cx| {
                    if let PaneContent::Browser { url } = content {
                        shown.update(cx, |browser, cx| browser.go(url, cx));
                    }
                });
                pane.browser = Some(view);
                pane
            }
        }
    }

    fn of<V: Render + Focusable>(view: Entity<V>, content: PaneContent, cx: &App) -> Self {
        Self { focus: view.focus_handle(cx), view: view.into(), browser: None, show: None, content }
    }

    fn showing(mut self, show: impl Fn(&PaneContent, &mut Window, &mut App) + 'static) -> Self {
        self.show = Some(std::rc::Rc::new(show));
        self
    }

    /// Brings the view to what the pane shows now.
    pub fn update(&mut self, pane: &Pane, hub: &Entity<Hub>, window: &mut Window, cx: &mut App) {
        if self.content == pane.content {
            return;
        }
        match &self.show {
            Some(show) => {
                show.clone()(&pane.content, window, cx);
                self.content = pane.content.clone();
            }
            None => *self = Self::new(pane, hub, window, cx),
        }
    }
}

pub fn icon(content: &PaneContent) -> IconName {
    match content {
        PaneContent::Terminal { run: Some(_), .. } => IconName::Play,
        PaneContent::Terminal { .. } => IconName::SquareTerminal,
        PaneContent::Editor { .. } => IconName::FileCode,
        PaneContent::Files => IconName::Folder,
        PaneContent::Git => IconName::GitBranch,
        PaneContent::Browser { .. } => IconName::Globe,
        PaneContent::Board { .. } => IconName::SquareKanban,
        PaneContent::Notes { .. } => IconName::NotebookPen,
        PaneContent::Canvas { .. } => IconName::PencilRuler,
        PaneContent::Debug => IconName::Bug,
    }
}
