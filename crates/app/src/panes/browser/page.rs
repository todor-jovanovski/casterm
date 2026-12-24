//! What a web page needs to lie in its pane like everything else, and what of it wry does not offer. The system draws
//! it, over what the window draws there.

#[cfg(target_os = "macos")]
pub use self::mac::{Awake, World, dim, leave_keyboard, picture, round, run};
#[cfg(not(target_os = "macos"))]
pub use self::others::{dim, leave_keyboard, picture, round};

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::OnceCell;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
    use objc2::{MainThreadMarker, msg_send, sel};
    use objc2_app_kit::NSImage;
    use objc2_foundation::{
        NSActivityOptions, NSError, NSNumber, NSPoint, NSProcessInfo, NSRect, NSSize, NSString, ns_string,
    };
    use objc2_quartz_core::CACornerMask;
    use objc2_web_kit::{WKContentWorld, WKSnapshotConfiguration, WKWebView};
    use wry::{WebView, WebViewExtMacOS as _};

    use crate::window::tiles::CORNER;

    /// Gives a page the lower corners of the pane it fills.
    pub fn round(page: &WebView) {
        let view = page.webview();
        view.setWantsLayer(true);
        if let Some(layer) = view.layer() {
            layer.setCornerRadius(f32::from(CORNER).into());
            layer.setMaskedCorners(CACornerMask::LayerMinXMaxYCorner | CACornerMask::LayerMaxXMaxYCorner);
            layer.setMasksToBounds(true);
        }
    }

    /// Lets some of the pane show through a page.
    pub fn dim(page: &WebView, shown: f32) {
        page.webview().setAlphaValue(shown.into());
    }

    /// Takes a picture of a page, or of the part of its view given as x, y, width and height, as many pixels wide as
    /// `width` says. It comes as a TIFF, which takes the main thread no work.
    pub fn picture(page: &WebView, part: Option<[f64; 4]>, width: f64, take: impl Fn(Vec<u8>) + 'static) {
        let Some(main) = MainThreadMarker::new() else { return };
        let taken = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
            // SAFETY: WebKit gives an image that lives as long as this call, or none.
            let Some(image) = (unsafe { image.as_ref() }) else { return };
            if let Some(image) = image.TIFFRepresentation() {
                take(image.to_vec());
            }
        });
        // SAFETY: both are made and used on the main thread, and WebKit keeps the block until it has called it.
        unsafe {
            let how = WKSnapshotConfiguration::new(main);
            let window = page.webview().window();
            // WebKit counts in points, and the window has more than one pixel for each.
            let scale = window.map_or(1.0, |window| window.backingScaleFactor());
            how.setSnapshotWidth(Some(&NSNumber::new_f64(width / scale)));
            if let Some([x, y, width, height]) = part {
                how.setRect(NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)));
            }
            page.webview().takeSnapshotWithConfiguration_completionHandler(Some(&how), &taken);
        }
    }

    /// Whose variables a script sees; the page's elements are there for all.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum World {
        Page,
        Casterm,
    }

    thread_local! {
        /// Kept, since WebKit forgets a world nobody has, and with it what a script left there.
        static OWN: OnceCell<Retained<WKContentWorld>> = const { OnceCell::new() };
    }

    /// Runs the body of an async function in a page, whatever its security policy, and gives the string it returns or
    /// why it failed.
    pub fn run(page: &WebView, body: &str, world: World, take: impl Fn(Result<String, String>) + 'static) {
        let Some(main) = MainThreadMarker::new() else { return };
        let done = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
            // SAFETY: WebKit gives a value or an error, which live as long as this call.
            let (value, error) = unsafe { (value.as_ref(), error.as_ref()) };
            take(match error {
                Some(error) => Err(reason(error)),
                None => {
                    Ok(value.and_then(|it| it.downcast_ref::<NSString>()).map(ToString::to_string).unwrap_or_default())
                }
            });
        });
        // SAFETY: this is the main thread, there are no arguments, and WebKit keeps the block until it has called it.
        unsafe {
            let world = match world {
                World::Page => WKContentWorld::pageWorld(main),
                World::Casterm => OWN
                    .with(|own| own.get_or_init(|| WKContentWorld::worldWithName(ns_string!("casterm"), main)).clone()),
            };
            let body = NSString::from_str(body);
            page.webview().callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                &body,
                None,
                None,
                &world,
                Some(&done),
            );
        }
    }

    /// What a script threw, which WebKit keeps beside its own words for that.
    fn reason(error: &NSError) -> String {
        let thrown = error.userInfo().objectForKey(ns_string!("WKJavaScriptExceptionMessage"));
        let thrown = thrown.and_then(|it| it.downcast_ref::<NSString>().map(ToString::to_string));
        thrown.unwrap_or_else(|| error.localizedDescription().to_string())
    }

    /// Leaves the keyboard where it is unless the user goes to a page, by a click or by a key of Casterm's. WebKit would
    /// give it to one that puts its focus in a field, as many do once they have loaded, and as a click of an agent's
    /// does. It does not promise to keep this, nor what [`Awake`] uses, so both are asked for first.
    pub fn leave_keyboard(page: &WebView) {
        let view = page.webview();
        if view.respondsToSelector(sel!(_setShouldSuppressFirstResponderChanges:)) {
            // SAFETY: the view has the method, which takes a BOOL.
            let () = unsafe { msg_send![&*view, _setShouldSuppressFirstResponderChanges: true] };
        }
    }

    /// Has a page go on as if it were looked at, for as long as this lives: WebKit draws no frames for a page in a
    /// covered window and holds back its timers, and macOS slows down an app that nobody sees.
    pub struct Awake {
        view: Retained<WKWebView>,
        activity: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    }

    impl Awake {
        pub fn new(page: &WebView) -> Self {
            let view = Retained::into_super(page.webview());
            let why = ns_string!("An agent uses a page");
            let activity = NSProcessInfo::processInfo()
                .beginActivityWithOptions_reason(NSActivityOptions::UserInitiatedAllowingIdleSystemSleep, why);
            let awake = Self { view, activity };
            awake.set(true);
            awake
        }

        fn set(&self, awake: bool) {
            if self.view.respondsToSelector(sel!(_setWindowOcclusionDetectionEnabled:)) {
                // SAFETY: the view has the method, which takes a BOOL.
                let () = unsafe { msg_send![&*self.view, _setWindowOcclusionDetectionEnabled: !awake] };
            }
            // WebKit only looks again as the view comes and goes.
            if !self.view.isHidden() {
                self.view.setHidden(true);
                self.view.setHidden(false);
            }
        }
    }

    impl Drop for Awake {
        fn drop(&mut self) {
            self.set(false);
            // SAFETY: it is the activity that began.
            unsafe { NSProcessInfo::processInfo().endActivity(&self.activity) };
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod others {
    use wry::WebView;

    pub fn round(_: &WebView) {}

    pub fn leave_keyboard(_: &WebView) {}

    pub fn dim(_: &WebView, _: f32) {}

    pub fn picture(_: &WebView, _: Option<[f64; 4]>, _: f64, _: impl Fn(Vec<u8>) + 'static) {}
}
