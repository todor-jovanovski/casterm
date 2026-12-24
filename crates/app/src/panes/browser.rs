//! The browser pane: the system's web view, which the user browses in and agents read and act on.

use std::sync::Arc;
use std::time::Duration;

use casterm_proto::{PaneContent, PaneId, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable, v_flex};
use gpui_kit::*;
use gpui_webview::WebView;
use serde_json::{Value, json};
use wry::{NewWindowResponse, PageLoadEvent, WebViewBuilder};

use super::page;
use crate::ui::{bar, icon_button};
use crate::window::commands::{BROWSER, Redo, SelectAll, Undo};
use crate::window::hub::{fail, request};
use crate::window::theme::ActiveTones;
use crate::window::windows;

pub struct BrowserPane {
    pane: PaneId,
    page: Option<Entity<WebView>>,
    address: Entity<InputState>,
    url: String,
    title: String,
    loading: bool,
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
}

const BLANK: &str = "about:blank";
pub const BAR: Pixels = px(38.0);
const READ: &str = include_str!("browser.js");
const EDIT: &str = r#"(key, shiftKey, command) => {
  let at = document.activeElement || document.body;
  while (at.contentDocument?.activeElement) at = at.contentDocument.activeElement;
  const names = { key, code: `Key${key.toUpperCase()}`, keyCode: key.toUpperCase().charCodeAt() };
  const how = { metaKey: true, shiftKey, bubbles: true, cancelable: true, composed: true };
  if (at.dispatchEvent(new KeyboardEvent("keydown", { ...names, ...how }))) at.ownerDocument.execCommand(command);
}"#;
/// How long a click, typing or loading may take to change the page before it is looked at.
const SETTLES: Duration = Duration::from_millis(350);
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
/// How often to look whether a page has loaded.
const LOOKS: Duration = Duration::from_millis(50);

impl BrowserPane {
    pub fn new(pane: PaneId, url: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tell, news) = flume::unbounded();
        let (title, load, open) = (tell.clone(), tell.clone(), tell);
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
            });
        let page = match WebView::build(builder, window, cx) {
            Ok(page) => {
                page::round(page.raw());
                Some(cx.new(|_| page))
            }
            Err(error) => {
                fail(format!("The browser does not start: {error}"), cx);
                None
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
        let entered = cx.subscribe_in(&address, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let typed = input.read(cx).value().trim().to_owned();
                this.go(&address_of(&typed), cx);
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

    /// Presses an editing key on the page, which may have its own way to undo or to select everything, and does what
    /// browsers do when it has none. Cutting, copying and pasting come to a page as events anyway.
    fn edit(&self, key: char, shift: bool, command: &str, window: &Window, cx: &mut App) {
        let Some(page) = self.page.as_ref().filter(|page| page.focus_handle(cx).is_focused(window)) else { return };
        let script = format!("({EDIT})({}, {shift}, {})", json!(key), json!(command));
        let _ = page.read(cx).raw().evaluate_script(&script);
        cx.stop_propagation();
    }

    pub fn go(&mut self, url: &str, cx: &mut Context<Self>) {
        if url != self.url
            && let Some(page) = &self.page
        {
            url.clone_into(&mut self.url);
            self.loading = true;
            page.update(cx, |page, _| page.load_url(url));
        }
    }

    /// The web view is the system's and stays on the screen until it is told otherwise.
    pub fn set_visible(&self, visible: bool, cx: &mut App) {
        if let Some(page) = &self.page {
            page.update(cx, |page, _| {
                if page.visible() != visible {
                    if visible { page.show() } else { page.hide() }
                }
            });
        }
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
        page::picture(page.read(cx).raw(), move |image| drop(taken.try_send(image)));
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
                self.loading = true;
                self.url = url;
            }
            News::Loaded(url) => {
                self.loading = false;
                self.url = url;
                self._picture = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SETTLES).await;
                    let _ = this.update(cx, |this, cx| this.take_picture(cx));
                });
            }
            News::NewWindow(target) => {
                return windows::open(Request::Open { target, line: None, pane: Some(self.pane), cwd: None }, cx);
            }
        }
        let title = if self.title.is_empty() { shown(&self.url) } else { self.title.clone() };
        let content = PaneContent::Browser { url: self.url.clone() };
        request(Request::Shows { pane: self.pane, content, title }, cx);
        cx.notify();
    }

    /// Runs a script as it is, and answers with the JSON of its value, or with nothing when it fails.
    fn run(&self, script: &str, cx: &mut App) -> Task<Result<String, String>> {
        let Some(page) = &self.page else { return Task::ready(Err("the browser did not start".into())) };
        let (answer, answered) = flume::bounded(1);
        let ran = page.read(cx).raw().evaluate_script_with_callback(script, move |value| drop(answer.send(value)));
        if let Err(error) = ran {
            return Task::ready(Err(error.to_string()));
        }
        cx.spawn(async move |cx| {
            let late = cx.background_executor().timer(ANSWERS_WITHIN);
            futures::select_biased! {
                text = futures::FutureExt::fuse(answered.recv_async()) => text.map_err(|_| "the page went away".into()),
                () = futures::FutureExt::fuse(late) => Err("the page does not answer".into()),
            }
        })
    }

    /// The value of an expression in the page, or what went wrong in it.
    fn evaluate(&self, expression: &str, cx: &mut App) -> Task<Result<Value, String>> {
        let ran = self.run(
            &format!(
                "(() => {{ try {{ const value = {expression}\n; return JSON.stringify({{ value: value ?? null }}); }} \
                 catch (error) {{ return JSON.stringify({{ error: String(error) }}); }} }})()"
            ),
            cx,
        );
        cx.spawn(async move |_| {
            // The answer is JSON in a string, which the web view gives as JSON again.
            let answer: String = serde_json::from_str(&ran.await?).map_err(|error| error.to_string())?;
            let mut answer: Value = serde_json::from_str(&answer).map_err(|error| error.to_string())?;
            match answer["error"].as_str() {
                Some(error) => Err(error.trim().to_owned()),
                None => Ok(answer["value"].take()),
            }
        })
    }

    /// Does what an agent asks of the page, once it is there.
    pub fn answer(&self, request: Request, cx: &mut Context<Self>) -> Task<Result<Value, String>> {
        cx.spawn(async move |this, cx| {
            Self::loaded(&this, cx).await;
            match request {
                Request::BrowserEval { script, .. } => {
                    let eval = format!("eval({})", json!(script));
                    match ask(&this, cx, |this, cx| this.evaluate(&eval, cx)).await {
                        // Pages may forbid `eval`. What goes wrong in a script that runs without it stays unknown.
                        Err(error) if error.starts_with("EvalError") => {
                            let value = ask(&this, cx, |this, cx| this.run(&script, cx)).await?;
                            serde_json::from_str(&value).map_err(|_| "the script failed, or has no value".into())
                        }
                        answer => answer,
                    }
                }
                Request::BrowserAct { reference, text, submit, .. } => {
                    let act = act_script(reference, text.as_deref(), submit);
                    ask(&this, cx, |this, cx| this.evaluate(&act, cx)).await?;
                    cx.background_executor().timer(SETTLES).await;
                    Self::loaded(&this, cx).await;
                    ask(&this, cx, |this, cx| this.evaluate(READ, cx)).await
                }
                _ => ask(&this, cx, |this, cx| this.evaluate(READ, cx)).await,
            }
        })
    }

    /// Waits until the page has loaded; one that never ends loading is taken as it is.
    async fn loaded(this: &WeakEntity<Self>, cx: &mut AsyncApp) {
        for _ in 0..ANSWERS_WITHIN.as_millis() / LOOKS.as_millis() {
            if !this.read_with(cx, |this, _| this.loading).unwrap_or_default() {
                break;
            }
            cx.background_executor().timer(LOOKS).await;
        }
    }
}

/// A picture as the window draws it, with blue first.
fn drawable(image: &[u8]) -> Option<Arc<RenderImage>> {
    let mut pixels = image::load_from_memory(image).ok()?.into_rgba8();
    pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

/// Has the page do something, if its pane is still there.
async fn ask<T: 'static>(
    browser: &WeakEntity<BrowserPane>,
    cx: &mut AsyncApp,
    ask: impl FnOnce(&BrowserPane, &mut App) -> Task<Result<T, String>>,
) -> Result<T, String> {
    let asked = browser.update(cx, |browser, cx| ask(browser, cx));
    asked.map_err(|_| "the browser pane was closed".to_owned())?.await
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

fn act_script(reference: u32, text: Option<&str>, submit: bool) -> String {
    let index = reference.saturating_sub(1);
    let act = match text {
        None => "element.click();".to_owned(),
        Some(text) => {
            let text = json!(text);
            format!(
                "element.focus();
                 if (element.isContentEditable) {{ element.textContent = {text}; }}
                 else {{
                   // Past the setter frameworks put on the element, so they notice the change.
                   const own = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), 'value');
                   own && own.set ? own.set.call(element, {text}) : (element.value = {text});
                 }}
                 element.dispatchEvent(new Event('input', {{ bubbles: true }}));
                 element.dispatchEvent(new Event('change', {{ bubbles: true }}));
                 if ({submit}) {{
                   const enter = {{ key: 'Enter', code: 'Enter', keyCode: 13, bubbles: true, cancelable: true }};
                   const goesOn = element.dispatchEvent(new KeyboardEvent('keydown', enter));
                   element.dispatchEvent(new KeyboardEvent('keyup', enter));
                   if (goesOn && element.form) element.form.requestSubmit();
                 }}"
            )
        }
    };
    format!(
        "(() => {{ const element = (window.__casterm || [])[{index}];
            if (!element || !element.isConnected) throw new Error('there is no control {reference} now; read the page again');
            element.scrollIntoView({{ block: 'center' }}); {act} return null; }})()"
    )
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
        let is_hidden = self.page.as_ref().is_some_and(|page| !page.read(cx).visible());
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
                    .child(icon_button("reload", reload, "Reload").on_click(with_page(cx, |page| {
                        let _ = page.raw().reload();
                    })))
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
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    // Until the system draws the page again.
                    .children(
                        is_hidden
                            .then(|| self.picture.clone())
                            .flatten()
                            .map(|picture| img(picture).absolute().inset_0().size_full().object_fit(ObjectFit::Cover)),
                    )
                    .children(self.page.clone()),
            )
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
