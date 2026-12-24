//! What a page asks and tells that wry does not pass on: its dialogs, the files it wants, its requests and its console.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use block2::Block;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_foundation::{
    NSArray, NSError, NSHTTPURLResponse, NSInteger, NSObject, NSString, NSURL, NSURLResponse, ns_string,
};
use objc2_web_kit::{
    WKContentWorld, WKScriptMessage, WKScriptMessageHandler, WKUIDelegate, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView,
};
use wry::{WebView, WebViewExtMacOS as _};

/// What a page asks or tells.
pub enum Heard {
    Asked(Dialog),
    /// It wants files, and got those an agent has for it, if there were any.
    WantedFiles {
        got: bool,
    },
    Requested(u64),
    /// A request is over: that it was refused or failed, and how, or nothing.
    Done {
        id: u64,
        trouble: Option<String>,
    },
    /// The page itself does not load.
    Unreachable(String),
    Said(String),
}

/// What a page asks before it goes on, which is a no where nobody answers.
pub struct Dialog {
    pub kind: Asks,
    pub message: String,
    answer: Option<Box<dyn FnOnce(Option<String>)>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asks {
    Alert,
    Confirm,
    /// For a text, with the one it proposes.
    Text(String),
}

impl Dialog {
    /// Answers the page: with a text or a yes, or with none for no.
    pub fn answer(mut self, answer: Option<String>) {
        if let Some(give) = self.answer.take() {
            give(answer);
        }
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        if let Some(give) = self.answer.take() {
            give(None);
        }
    }
}

type Tell = Rc<dyn Fn(Heard)>;

/// Listens to a page for as long as it lives, since WebKit does not keep who listens.
pub struct Listener {
    asked: Retained<Asked>,
    _requests: Retained<Requests>,
    /// Hears the console once an agent uses the page.
    console: Option<Retained<Console>>,
    tell: Tell,
}

const CONSOLE: &str = include_str!("console.js");

impl Listener {
    pub fn new(page: &WebView, tell: impl Fn(Heard) + 'static) -> Option<Self> {
        let (main, tell): (_, Tell) = (MainThreadMarker::new()?, Rc::new(tell));
        let view = page.webview();
        // SAFETY: both delegates are used on this thread only, and this keeps them for as long as the page may ask.
        unsafe {
            let ivars = AskedIvars { tell: tell.clone(), wry: view.UIDelegate()?, files: RefCell::default() };
            let asked: Retained<Asked> = msg_send![super(main.alloc::<Asked>().set_ivars(ivars)), init];
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*asked)));
            let requests: Retained<Requests> = msg_send![super(main.alloc::<Requests>().set_ivars(tell.clone())), init];
            if view.respondsToSelector(sel!(_setResourceLoadDelegate:)) {
                let () = msg_send![&*view, _setResourceLoadDelegate: &*requests];
            }
            Some(Self { asked, _requests: requests, console: None, tell })
        }
    }

    /// Hears the console from now on. In the inspector, messages then come from the script that listens rather than from
    /// the page's own, so a page that no agent uses is left alone.
    pub fn hear_console(&mut self, page: &WebView) {
        let Some(main) = MainThreadMarker::new().filter(|_| self.console.is_none()) else { return };
        // SAFETY: these are the page's own, on this thread, and the names are used once.
        unsafe {
            let console: Retained<Console> =
                msg_send![super(main.alloc::<Console>().set_ivars(self.tell.clone())), init];
            let (manager, world) = (page.manager(), WKContentWorld::pageWorld(main));
            let handler = ProtocolObject::from_ref(&*console);
            manager.addScriptMessageHandler_contentWorld_name(handler, &world, ns_string!("casterm"));
            let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(main),
                &NSString::from_str(CONSOLE),
                WKUserScriptInjectionTime::AtDocumentStart,
                false,
            );
            manager.addUserScript(&script);
            self.console = Some(console);
        }
        let _ = page.evaluate_script(CONSOLE);
    }

    /// Has files ready for a page that asks for some, or none any more.
    pub fn offer(&self, files: Option<Vec<PathBuf>>) {
        self.asked.ivars().files.replace(files);
    }
}

struct AskedIvars {
    tell: Tell,
    /// Wry's own delegate, which does whatever is not done here.
    wry: Retained<ProtocolObject<dyn WKUIDelegate>>,
    files: RefCell<Option<Vec<PathBuf>>>,
}

define_class!(
    // SAFETY: NSObject asks nothing of what extends it.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = AskedIvars]
    struct Asked;

    // SAFETY: the methods have the signatures AppKit and WebKit call them with.
    unsafe impl NSObjectProtocol for Asked {
        #[unsafe(method(respondsToSelector:))]
        fn responds_to(&self, selector: Sel) -> bool {
            // SAFETY: every object has this method.
            let own: bool = unsafe { msg_send![super(self), respondsToSelector: selector] };
            own || self.ivars().wry.respondsToSelector(selector)
        }
    }

    // SAFETY: as above.
    unsafe impl WKUIDelegate for Asked {
        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn alert(&self, _: &WKWebView, message: &NSString, _: &AnyObject, done: &Block<dyn Fn()>) {
            let done = done.copy();
            self.ask(Asks::Alert, message, move |_| done.call(()));
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn confirm(&self, _: &WKWebView, message: &NSString, _: &AnyObject, done: &Block<dyn Fn(Bool)>) {
            let done = done.copy();
            self.ask(Asks::Confirm, message, move |answer| done.call((Bool::new(answer.is_some()),)));
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn prompt(
            &self,
            _: &WKWebView,
            message: &NSString,
            proposed: Option<&NSString>,
            _: &AnyObject,
            done: &Block<dyn Fn(*mut NSString)>,
        ) {
            let done = done.copy();
            let proposed = proposed.map(ToString::to_string).unwrap_or_default();
            self.ask(Asks::Text(proposed), message, move |answer| {
                let answer = answer.map(|answer| NSString::from_str(&answer));
                done.call((answer.as_deref().map_or(std::ptr::null_mut(), |it| std::ptr::from_ref(it).cast_mut()),));
            });
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn files(
            &self,
            view: &WKWebView,
            parameters: &AnyObject,
            frame: &AnyObject,
            done: &Block<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            let Some(files) = self.ivars().files.borrow_mut().as_mut().map(std::mem::take) else {
                // SAFETY: wry's delegate has this method on macOS, and takes what WebKit gave to this one.
                return unsafe {
                    msg_send![
                        &*self.ivars().wry,
                        webView: view,
                        runOpenPanelWithParameters: parameters,
                        initiatedByFrame: frame,
                        completionHandler: done,
                    ]
                };
            };
            let urls: Vec<_> =
                files.iter().map(|file| NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()))).collect();
            let urls = (!urls.is_empty()).then(|| NSArray::from_retained_slice(&urls));
            done.call((urls.as_deref().map_or(std::ptr::null_mut(), |it| std::ptr::from_ref(it).cast_mut()),));
            (self.ivars().tell)(Heard::WantedFiles { got: urls.is_some() });
        }
    }

    impl Asked {
        #[unsafe(method_id(forwardingTargetForSelector:))]
        fn forwards_to(&self, _: Sel) -> Option<Retained<AnyObject>> {
            Some(self.ivars().wry.clone().into())
        }
    }
);

impl Asked {
    fn ask(&self, kind: Asks, message: &NSString, answer: impl FnOnce(Option<String>) + 'static) {
        let dialog = Dialog { kind, message: message.to_string(), answer: Some(Box::new(answer)) };
        (self.ivars().tell)(Heard::Asked(dialog));
    }
}

define_class!(
    // SAFETY: NSObject asks nothing of what extends it.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Tell]
    struct Requests;

    // SAFETY: WebKit finds these by their selectors, and they have the signatures it calls them with.
    impl Requests {
        #[unsafe(method(webView:resourceLoad:didSendRequest:))]
        fn sent(&self, _: &WKWebView, load: &AnyObject, _: &AnyObject) {
            (self.ivars())(Heard::Requested(number(load)));
        }

        #[unsafe(method(webView:resourceLoad:didCompleteWithError:response:))]
        fn done(&self, _: &WKWebView, load: &AnyObject, error: Option<&NSError>, response: Option<&NSURLResponse>) {
            // A page that goes elsewhere gives up what it asked for.
            const GIVEN_UP: NSInteger = -999;
            let error = error.filter(|error| error.code() != GIVEN_UP).map(|it| it.localizedDescription().to_string());
            let status = response.and_then(|it| it.downcast_ref::<NSHTTPURLResponse>()).map(|it| it.statusCode());
            let trouble = error.clone().or_else(|| status.filter(|it| *it >= 400).map(|it| it.to_string()));
            let trouble = trouble.map(|why| {
                let (method, url) = (text(load, "originalHTTPMethod"), text(load, "originalURL"));
                format!("{method} {url}: {why}")
            });
            let (tell, id) = (self.ivars(), number(load));
            match error.filter(|_| is_page(load)) {
                Some(error) => {
                    tell(Heard::Done { id, trouble: None });
                    tell(Heard::Unreachable(error));
                }
                None => tell(Heard::Done { id, trouble }),
            }
        }
    }
);

fn number(load: &AnyObject) -> u64 {
    // SAFETY: WebKit's own description of a load has this, as whoever hears of loads gets one.
    unsafe { msg_send![load, resourceLoadID] }
}

fn text(load: &AnyObject, what: &str) -> String {
    // SAFETY: as above; its fields are read by their names, and described in words.
    let value: Option<Retained<NSObject>> = unsafe { msg_send![load, valueForKey: &*NSString::from_str(what)] };
    // SAFETY: every object describes itself.
    value.map(|value| unsafe { Retained::<NSString>::to_string(&msg_send![&*value, description]) }).unwrap_or_default()
}

/// Whether what loads is the page rather than something in it.
fn is_page(load: &AnyObject) -> bool {
    const DOCUMENT: NSInteger = 3;
    // SAFETY: as above.
    unsafe {
        let kind: NSInteger = msg_send![load, resourceType];
        let within: Option<Retained<AnyObject>> = msg_send![load, parentFrame];
        kind == DOCUMENT && within.is_none()
    }
}

define_class!(
    // SAFETY: NSObject asks nothing of what extends it.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Tell]
    struct Console;

    // SAFETY: the protocol asks nothing more of the class.
    unsafe impl NSObjectProtocol for Console {}

    // SAFETY: the method has the signature WebKit calls it with.
    unsafe impl WKScriptMessageHandler for Console {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn said(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: this is the main thread, where messages are read.
            let body = unsafe { message.body() };
            if let Some(body) = body.downcast_ref::<NSString>() {
                (self.ivars())(Heard::Said(body.to_string()));
            }
        }
    }
);
