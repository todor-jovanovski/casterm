//! The browser pane: the system's web view, which the user browses in and agents read and act on.

use std::time::Duration;

use casterm_proto::{PaneContent, PaneId, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::*;
use gpui_webview::WebView;
use serde_json::{Value, json};
use wry::{NewWindowResponse, PageLoadEvent, WebViewBuilder};

use crate::window::hub::{Hub, HubEvent};

pub struct BrowserPane {
    pane: PaneId,
    hub: Entity<Hub>,
    page: Option<Entity<WebView>>,
    address: Entity<InputState>,
    url: String,
    title: String,
    loading: bool,
    focus: FocusHandle,
    _address: Subscription,
}

/// What the page tells the pane.
enum News {
    Title(String),
    Loading(String),
    Loaded(String),
    NewWindow(String),
}

const READ: &str = include_str!("browser.js");
/// How long a click or typing may take to change the page before an agent reads it again.
const SETTLES: Duration = Duration::from_millis(350);
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);

impl BrowserPane {
    pub fn new(pane: PaneId, url: String, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            Ok(page) => Some(cx.new(|_| page)),
            Err(error) => {
                let words = format!("The browser does not start: {error}");
                hub.update(cx, |_, cx| cx.emit(HubEvent::Failed(words)));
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
        let mut browser = Self {
            pane,
            hub,
            page,
            address,
            url: String::new(),
            title: String::new(),
            loading: false,
            focus,
            _address: entered,
        };
        browser.go(&url, cx);
        if url == "about:blank" {
            browser.address.update(cx, |address, cx| address.focus(window, cx));
        }
        browser
    }

    pub fn go(&mut self, url: &str, cx: &mut Context<Self>) {
        if url != self.url
            && let Some(page) = &self.page
        {
            url.clone_into(&mut self.url);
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
            }
            News::NewWindow(url) => {
                let request = Request::Open { target: url, line: None, pane: Some(self.pane), cwd: None };
                return self.hub.update(cx, |hub, cx| hub.request(request, cx));
            }
        }
        let title = if self.title.is_empty() { shown(&self.url) } else { self.title.clone() };
        let request =
            Request::Shows { pane: self.pane, content: PaneContent::Browser { url: self.url.clone() }, title };
        self.hub.update(cx, |hub, cx| hub.request(request, cx));
        cx.notify();
    }

    /// Runs a script in the page and answers with its value.
    fn evaluate(&self, script: &str, cx: &mut App) -> Task<Result<Value, String>> {
        let Some(page) = &self.page else { return Task::ready(Err("the browser did not start".into())) };
        let (answer, answered) = flume::bounded(1);
        // A value that is no JSON, or an error, comes back as words.
        let wrapped = format!(
            "(() => {{ try {{ const value = eval({}); return JSON.stringify({{ value: value === undefined ? null : value }}); }} \
             catch (error) {{ return JSON.stringify({{ error: String(error) }}); }} }})()",
            json!(script)
        );
        let ran = page.read(cx).raw().evaluate_script_with_callback(&wrapped, move |value| drop(answer.send(value)));
        if let Err(error) = ran {
            return Task::ready(Err(error.to_string()));
        }
        cx.spawn(async move |cx| {
            let late = cx.background_executor().timer(ANSWERS_WITHIN);
            let text = futures::select_biased! {
                text = futures::FutureExt::fuse(answered.recv_async()) => text.map_err(|error| error.to_string())?,
                () = futures::FutureExt::fuse(late) => return Err("the page does not answer".into()),
            };
            // The web view gives the string as JSON, which holds the answer as JSON again.
            let inner = serde_json::from_str::<String>(&text).unwrap_or(text);
            let mut answer: Value = serde_json::from_str(&inner).map_err(|error| error.to_string())?;
            match answer["error"].as_str() {
                Some(error) => Err(error.to_owned()),
                None => Ok(answer["value"].take()),
            }
        })
    }

    /// Does what an agent asks of the page.
    pub fn answer(&self, request: &Request, cx: &mut Context<Self>) -> Task<Result<Value, String>> {
        match request {
            Request::BrowserEval { script, .. } => self.evaluate(script, cx),
            Request::BrowserAct { reference, text, submit, .. } => {
                let act = act_script(*reference, text.as_deref(), *submit);
                let acting = self.evaluate(&act, cx);
                cx.spawn(async move |this, cx| {
                    acting.await?;
                    cx.background_executor().timer(SETTLES).await;
                    let read =
                        this.update(cx, |this, cx| this.evaluate(READ, cx)).map_err(|error| error.to_string())?;
                    read.await
                })
            }
            _ => self.evaluate(READ, cx),
        }
    }

    fn with_page(&self, cx: &mut Context<Self>, act: impl FnOnce(&mut WebView)) {
        if let Some(page) = &self.page {
            page.update(cx, |page, _| act(page));
        }
    }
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
    if url == "about:blank" {
        String::new()
    } else {
        url.trim_start_matches("https://").trim_end_matches('/').to_owned()
    }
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
        let button = |name: &'static str, icon: IconName, tip: &'static str| {
            Button::new(name).ghost().small().icon(Icon::new(icon)).tooltip(tip)
        };
        let reload = if self.loading { IconName::LoaderCircle } else { IconName::RotateCw };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(38.0))
                    .px_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(button("back", IconName::ArrowLeft, "Back").on_click(cx.listener(|this, _, _, cx| {
                        this.with_page(cx, |page| drop(page.back()));
                    })))
                    .child(button("forward", IconName::ArrowRight, "Forward").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.with_page(cx, |page| drop(page.forward()));
                        },
                    )))
                    .child(button("reload", reload, "Reload").on_click(cx.listener(|this, _, _, cx| {
                        this.with_page(cx, |page| drop(page.raw().reload()));
                    })))
                    .child(div().flex_1().child(Input::new(&self.address).small()))
                    .child(button("inspect", IconName::Code, "Inspect").on_click(cx.listener(|this, _, _, cx| {
                        this.with_page(cx, |page| page.raw().open_devtools());
                    })))
                    .child(
                        button("outside", IconName::ExternalLink, "Open in the system's browser")
                            .on_click(cx.listener(|this, _, _, cx| cx.open_url(&this.url))),
                    ),
            )
            .child(div().flex_1().min_h_0().children(self.page.clone()))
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
