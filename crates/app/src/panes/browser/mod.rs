//! The browser pane: the system's web view, which the user browses in and agents use beside them.

mod agent;
mod heard;
mod input;
mod outline;
mod page;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use casterm_proto::{PaneContent, PaneId, Request, paths};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable, v_flex};
use gpui_kit::*;
use gpui_webview::WebView;
use serde_json::json;
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{NewWindowResponse, PageLoadEvent, PermissionResponse, Rect, WebViewBuilder};

use self::agent::Agents;
use self::heard::{Asks, Dialog, Heard, Listener};
use crate::ui::{bar, icon_button};
use crate::window::commands::{BROWSER, Redo, SelectAll, Undo};
use crate::window::hub::{ask_for_text, fail, request, tell};
use crate::window::island::{Note, ask_which};
use crate::window::light;
use crate::window::theme::ActiveTones;
use crate::window::windows;

pub struct BrowserPane {
    pane: PaneId,
    page: Option<Entity<WebView>>,
    address: Entity<InputState>,
    url: String,
    title: String,
    loading: bool,
    /// Why the page cannot be shown.
    unreachable: Option<String>,
    listener: Option<Listener>,
    agents: Agents,
    /// The size of the page's view, where an agent gave it one of its own.
    size: Option<Size<Pixels>>,
    /// Whether the pane is in the tab that shows.
    in_view: bool,
    /// Has the page go on for an agent though nobody sees it.
    awake: Option<page::Awake>,
    /// How much of the page shows, which is less in the shade.
    shown: f32,
    /// The page as it was in view last, to be seen from above.
    picture: Option<Arc<RenderImage>>,
    focus: FocusHandle,
    /// Takes the picture once the page has drawn itself.
    _picture: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// What the page tells the pane.
enum News {
    Title(String),
    Loading(String),
    Loaded(String),
    NewWindow(String),
    Downloads,
    /// A file is in the downloads, or could not be fetched.
    Downloaded(Option<PathBuf>),
    Heard(Heard),
}

const BLANK: &str = "about:blank";
pub const BAR: Pixels = px(38.0);
const EDIT: &str = r#"(key, shiftKey, command) => {
  let at = document.activeElement || document.body;
  while (at.contentDocument?.activeElement) at = at.contentDocument.activeElement;
  const names = { key, code: `Key${key.toUpperCase()}`, keyCode: key.toUpperCase().charCodeAt() };
  const how = { metaKey: true, shiftKey, bubbles: true, cancelable: true, composed: true };
  if (at.dispatchEvent(new KeyboardEvent("keydown", { ...names, ...how }))) at.ownerDocument.execCommand(command);
}"#;
/// How long a page takes to draw itself once it has loaded.
const DRAWS_WITHIN: Duration = Duration::from_millis(350);
/// The view of a page that was never shown, which agents may use all the same.
const UNSEEN: Size<Pixels> = Size { width: px(1280.0), height: px(800.0) };
/// How wide a picture of a page is that is seen small, and for a moment as large as the page.
const SEEN_SMALL: f64 = 1440.0;
/// Where a page is while an agent uses it and nobody sees it.
const ASIDE: f64 = -20_000.0;

/// Presses an editing key on a page, which may have its own way to undo or to select everything, and does what browsers
/// do when it has none.
fn edit(key: char, shift: bool, command: &str) -> String {
    format!("({EDIT})({}, {shift}, {})", json!(key), json!(command))
}

impl BrowserPane {
    pub fn new(pane: PaneId, url: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tell, news) = flume::unbounded();
        let (title, load, open, heard) = (tell.clone(), tell.clone(), tell.clone(), tell.clone());
        let (downloads, downloaded) = (tell.clone(), tell);
        let builder = WebViewBuilder::new()
            .with_devtools(true)
            .with_back_forward_navigation_gestures(true)
            .with_document_title_changed_handler(move |words| drop(title.send(News::Title(words))))
            .with_on_page_load_handler(move |event, url| {
                let news = match event {
                    PageLoadEvent::Started => News::Loading(url),
                    PageLoadEvent::Finished => News::Loaded(url),
                };
                let _ = load.send(news);
            })
            .with_new_window_req_handler(move |url, _| {
                let _ = open.send(News::NewWindow(url));
                NewWindowResponse::Deny
            })
            // Wry lets every page use the camera and the microphone unless it is told to ask.
            .with_permission_handler(|_| PermissionResponse::Default)
            .with_download_started_handler(move |_, path| {
                *path = free_place(&paths::user_home().join("Downloads"), path);
                downloads.send(News::Downloads).is_ok()
            })
            .with_download_completed_handler(move |_, path, worked| {
                let _ = downloaded.send(News::Downloaded(path.filter(|_| worked)));
            });
        let (page, listener) = match WebView::build(builder, window, cx) {
            Ok(page) => {
                page::round(page.raw());
                page::leave_keyboard(page.raw());
                let listener = Listener::new(page.raw(), move |what| drop(heard.send(News::Heard(what))));
                (Some(cx.new(|_| page)), listener)
            }
            Err(error) => {
                fail(format!("The browser does not start: {error}"), cx);
                (None, None)
            }
        };
        cx.spawn(async move |this, cx| {
            while let Ok(news) = news.recv_async().await {
                if this.update(cx, |this, cx| this.hear(news, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let address =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search, or an address").default_value(shown(&url)));
        let entered = cx.subscribe_in(&address, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let typed = input.read(cx).value().trim().to_owned();
                this.go(&address_of(&typed), cx);
                this.focus_page(window, cx);
            }
        });
        let focus = cx.focus_handle();
        let focused = cx.on_focus(&focus, window, Self::focus_page);
        let mut browser = Self {
            pane,
            page,
            address,
            url: String::new(),
            title: String::new(),
            loading: false,
            unreachable: None,
            listener,
            agents: Agents::default(),
            size: None,
            in_view: false,
            awake: None,
            shown: 1.0,
            picture: None,
            focus,
            _picture: Task::ready(()),
            _subscriptions: [entered, focused],
        };
        browser.go(&url, cx);
        browser
    }

    /// Gives the keyboard to the page, or to the address where there is no page yet.
    fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.page {
            Some(page) if self.url != BLANK => {
                page.focus_handle(cx).focus(window, cx);
                let _ = page.read(cx).focus();
            }
            _ => self.address.update(cx, |address, cx| address.focus(window, cx)),
        }
    }

    /// Does what the menu bar asks of the page the user is in. Cutting, copying and pasting come to it as events anyway.
    fn edit(&self, key: char, shift: bool, command: &str, window: &Window, cx: &mut App) {
        let Some(page) = self.page.as_ref().filter(|page| page.focus_handle(cx).is_focused(window)) else { return };
        let _ = page.read(cx).raw().evaluate_script(&edit(key, shift, command));
        cx.stop_propagation();
    }

    pub fn go(&mut self, url: &str, cx: &mut Context<Self>) {
        if url != self.url {
            self.load(url, cx);
        }
    }

    /// Loads an address, also the one that is there.
    fn load(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Some(page) = &self.page {
            url.clone_into(&mut self.url);
            (self.loading, self.unreachable) = (true, None);
            page.update(cx, |page, _| page.load_url(url));
            self.place(cx);
            cx.notify();
        }
    }

    /// Loads the page again, or goes to it where it could not be reached.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.unreachable.is_some() {
            let url = self.url.clone();
            self.load(&url, cx);
        } else if let Some(page) = &self.page {
            let _ = page.read(cx).raw().reload();
        }
    }

    /// The web view is the system's and stays on the screen until it is told otherwise.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.in_view != visible {
            self.in_view = visible;
            self.place(cx);
        }
    }

    /// Shows the page in its pane, hides it, or has it go on aside while an agent uses it.
    fn place(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.page.clone() else { return };
        let is_shown = self.in_view && self.unreachable.is_none();
        page.update(cx, |page, _| {
            if is_shown {
                page.show();
            } else if self.agents.is_used() {
                let was = Some(page.bounds().size).filter(|size| size.width > px(1.0));
                let Size { width, height } = self.size.or(was).unwrap_or(UNSEEN);
                let aside = Rect {
                    position: LogicalPosition::new(ASIDE, 0.0).into(),
                    size: LogicalSize::new(f64::from(width), f64::from(height)).into(),
                };
                let _ = page.set_bounds(aside);
                page.show();
            } else {
                page.hide();
            }
        });
        if !self.agents.is_used() {
            self.awake = None;
        } else if self.awake.is_none() {
            self.awake = Some(page::Awake::new(page.read(cx).raw()));
        }
    }

    /// Gives the page a view of its own size, or the pane's again.
    fn resize(&mut self, size: Option<Size<Pixels>>, cx: &mut Context<Self>) {
        self.size = size;
        self.place(cx);
        cx.notify();
    }

    /// Lets some of the pane show through the page, as the window does itself with what it draws in the shade.
    pub fn dim(&mut self, shown: f32, cx: &App) {
        if let Some(page) = self.page.as_ref().filter(|_| self.shown != shown) {
            self.shown = shown;
            page::dim(page.read(cx).raw(), shown);
        }
    }

    /// Keeps the page as it is in view, for when its pane is seen from above, where the system cannot draw it.
    pub fn take_picture(&self, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_ref().filter(|page| page.read(cx).visible()) else { return };
        let (taken, picture) = flume::bounded(1);
        page::picture(page.read(cx).raw(), None, SEEN_SMALL, move |image| drop(taken.try_send(image)));
        cx.spawn(async move |this, cx| {
            let Ok(image) = picture.recv_async().await else { return };
            let picture = cx.background_spawn(async move { drawable(&image) }).await;
            let _ = this.update(cx, |this, cx| {
                this.picture = picture.or(this.picture.take());
                cx.notify();
            });
        })
        .detach();
    }

    pub fn picture(&self) -> Option<Arc<RenderImage>> {
        self.picture.clone()
    }

    fn hear(&mut self, news: News, cx: &mut Context<Self>) {
        match news {
            News::Title(title) => self.title = title,
            News::Loading(url) => {
                (self.loading, self.unreachable) = (true, None);
                self.url = url;
            }
            News::Loaded(url) => {
                self.loading = false;
                self.url = url;
                self._picture = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DRAWS_WITHIN).await;
                    let _ = this.update(cx, |this, cx| this.take_picture(cx));
                });
            }
            News::NewWindow(target) if self.agents.is_acting() => return agent::open_beside(self.pane, target, cx),
            News::NewWindow(target) => {
                let open = Request::Open { target, line: None, pane: Some(self.pane), cwd: None, background: false };
                return windows::open(open, cx);
            }
            News::Downloads => return self.agents.downloads(true),
            News::Downloaded(file) => return self.downloaded(file, cx),
            News::Heard(Heard::Asked(dialog)) if self.agents.may_answer() => return self.agents.answer(dialog),
            News::Heard(Heard::Asked(dialog)) => {
                self.agents.happened(format!("The page asks the user \"{}\" and waits for them", dialog.message));
                return ask_user(dialog, shown(&self.url), cx);
            }
            News::Heard(Heard::WantedFiles { got }) => return self.agents.wanted_files(got),
            News::Heard(Heard::Requested(id)) => return self.agents.requested(id),
            News::Heard(Heard::Done { id, trouble }) => return self.agents.done(id, trouble),
            News::Heard(Heard::Said(line)) => return self.agents.log(line),
            News::Heard(Heard::Unreachable(why)) => {
                (self.loading, self.unreachable) = (false, Some(why));
                self.title.clear();
                self.place(cx);
            }
        }
        let title = if self.title.is_empty() { shown(&self.url) } else { self.title.clone() };
        let content = PaneContent::Browser { url: self.url.clone() };
        request(Request::Shows { pane: self.pane, content, title }, cx);
        cx.notify();
    }

    fn downloaded(&mut self, file: Option<PathBuf>, cx: &mut Context<Self>) {
        self.agents.downloads(false);
        match file {
            Some(file) if self.agents.is_acting() => self.agents.happened(format!("Downloaded {}", file.display())),
            Some(file) => tell(Note::done(format!("Downloaded {}", paths::short(&file))), cx),
            None => fail("The download failed", cx),
        }
    }
}

impl BrowserPane {
    fn render_unreachable(&self, why: &str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_2()
            .child(div().text_color(cx.tones().ink.text).child(format!("{} does not load", shown(&self.url))))
            .child(div().text_sm().text_color(cx.tones().ink.faint).child(why.to_owned()))
            .child(
                Button::new("again").small().label("Try again").on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
    }
}

/// Asks the user what a page asks, which waits for them. Whatever closes the question says no.
fn ask_user(dialog: Dialog, by: String, cx: &mut App) {
    const FINE: &[&str] = &["OK"];
    let question = dialog.message.clone();
    if let Asks::Text(proposed) = &dialog.kind {
        let (proposed, dialog) = (proposed.clone(), std::cell::Cell::new(Some(dialog)));
        return ask_for_text(question, proposed, cx, move |text, _, _| {
            if let Some(dialog) = dialog.take() {
                dialog.answer(Some(text));
            }
        });
    }
    let ask = move |window: &mut Window, cx: &mut App| ask_which(question, by, FINE, window, cx);
    windows::ask_user(ask, |answer, _| dialog.answer(answer.map(|_| String::new())), cx);
}

/// A place for a file in a folder that nothing has yet.
fn free_place(folder: &Path, file: &Path) -> PathBuf {
    let part = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let (stem, extension) = (part(file.file_stem()), part(file.extension()));
    let stem = if stem.is_empty() { "download".to_owned() } else { stem };
    let named = |number: usize| {
        let number = if number > 1 { format!(" {number}") } else { String::new() };
        folder.join(if extension.is_empty() {
            format!("{stem}{number}")
        } else {
            format!("{stem}{number}.{extension}")
        })
    };
    (1..).map(named).find(|place| !place.exists()).unwrap_or_else(|| named(1))
}

/// A picture as the window draws it, with blue first.
fn drawable(image: &[u8]) -> Option<Arc<RenderImage>> {
    let mut pixels = image::load_from_memory(image).ok()?.into_rgba8();
    pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

/// Does something with the page when a button is clicked.
fn with_page(
    cx: &mut Context<BrowserPane>,
    act: impl Fn(&mut WebView) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, _, _, cx| {
        if let Some(page) = &this.page {
            page.update(cx, |page, _| act(page));
        }
    })
}

/// An address as people read it.
fn shown(url: &str) -> String {
    if url == BLANK { String::new() } else { url.trim_start_matches("https://").trim_end_matches('/').to_owned() }
}

/// What someone typed, as an address or as a search for it.
fn address_of(typed: &str) -> String {
    let local = typed.starts_with("localhost") || typed.starts_with("127.0.0.1") || typed.starts_with("[::1]");
    if typed.contains("://") || typed.starts_with("about:") {
        typed.to_owned()
    } else if local {
        format!("http://{typed}")
    } else if typed.contains('.') && !typed.contains(' ') {
        format!("https://{typed}")
    } else {
        url::Url::parse_with_params("https://duckduckgo.com/", [("q", typed)]).map(String::from).unwrap_or_default()
    }
}

impl Focusable for BrowserPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for BrowserPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.address.focus_handle(cx).is_focused(window) {
            let shown = shown(&self.url);
            if self.address.read(cx).value() != shown {
                self.address.update(cx, |address, cx| address.set_value(shown, window, cx));
            }
        }
        let browser = cx.weak_entity();
        // Those of agents never come through the window.
        let clicks = canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if phase.capture() && bounds.contains(&event.position) {
                        let _ = browser.update(cx, |browser, _| browser.agents.user_clicked());
                    }
                });
            },
        );
        let clicks = clicks.absolute().inset_0();
        let touched = self.agents.touched();
        if touched.is_some() {
            window.request_animation_frame();
        }
        let reload = if self.loading { IconName::LoaderCircle } else { IconName::RotateCw };
        v_flex()
            .size_full()
            .key_context(BROWSER)
            .track_focus(&self.focus)
            // Before the web view, which selects everything on every page.
            .capture_action(cx.listener(|this, _: &Undo, window, cx| this.edit('z', false, "undo", window, cx)))
            .capture_action(cx.listener(|this, _: &Redo, window, cx| this.edit('z', true, "redo", window, cx)))
            .capture_action(
                cx.listener(|this, _: &SelectAll, window, cx| this.edit('a', false, "selectAll", window, cx)),
            )
            .child(
                bar()
                    .h(BAR)
                    .gap_1()
                    .child(icon_button("back", IconName::ArrowLeft, "Back").on_click(with_page(cx, |page| {
                        let _ = page.back();
                    })))
                    .child(icon_button("forward", IconName::ArrowRight, "Forward").on_click(with_page(cx, |page| {
                        let _ = page.forward();
                    })))
                    .child(
                        icon_button("reload", reload, "Reload").on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .rounded(px(7.0))
                            .bg(cx.tones().well)
                            .child(Input::new(&self.address).small().appearance(false)),
                    )
                    .child(
                        icon_button("inspect", IconName::Code, "Inspect")
                            .on_click(with_page(cx, |page| page.raw().open_devtools())),
                    )
                    .child(
                        icon_button("outside", IconName::ExternalLink, "Open in the system's browser")
                            .on_click(cx.listener(|this, _, _, cx| cx.open_url(&this.url))),
                    ),
            )
            .child(match &self.unreachable {
                Some(why) => self.render_unreachable(why, cx).into_any_element(),
                None => div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    // Until the system draws the page again.
                    .children(
                        (!self.in_view)
                            .then(|| self.picture.clone())
                            .flatten()
                            .map(|picture| img(picture).absolute().inset_0().size_full().object_fit(ObjectFit::Cover)),
                    )
                    // Not while it goes on aside, from where this would bring it back too soon.
                    .children(self.page.clone().filter(|_| self.in_view).map(|page| {
                        let view = match self.size {
                            Some(size) => div().flex_none().w(size.width).h(size.height).mx_auto(),
                            None => div().size_full(),
                        };
                        let touched = touched.map(|(at, strength)| deferred(light::touched(at, strength, cx)));
                        view.relative().child(page).child(clicks).children(touched)
                    }))
                    .into_any_element(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::address_of;

    #[test]
    fn what_is_typed_is_an_address_or_a_search() {
        assert_eq!(address_of("localhost:5173/a"), "http://localhost:5173/a");
        assert_eq!(address_of("docs.rs/gpui"), "https://docs.rs/gpui");
        assert_eq!(address_of("rust ropes"), "https://duckduckgo.com/?q=rust+ropes");
    }
}
