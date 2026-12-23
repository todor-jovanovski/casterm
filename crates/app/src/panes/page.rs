//! What a web page needs to lie in its pane like everything else. The system draws it, over what the window draws there.

#[cfg(target_os = "macos")]
pub use self::mac::{dim, picture, round};
#[cfg(not(target_os = "macos"))]
pub use self::others::{dim, picture, round};

#[cfg(target_os = "macos")]
mod mac {
    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::{NSDictionary, NSError, NSNumber};
    use objc2_quartz_core::CACornerMask;
    use objc2_web_kit::WKSnapshotConfiguration;
    use wry::{WebView, WebViewExtMacOS as _};

    use crate::window::tiles::CORNER;

    /// How wide a picture of a page is, which is only seen small.
    const WIDTH: f64 = 480.0;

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

    /// Takes a picture of a page as it is in view, and hands it over as a PNG.
    pub fn picture(page: &WebView, take: impl Fn(Vec<u8>) + 'static) {
        let Some(main) = MainThreadMarker::new() else { return };
        let taken = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
            // SAFETY: WebKit gives an image that lives as long as this call, or none.
            let Some(image) = (unsafe { image.as_ref() }) else { return };
            let bitmap = image.TIFFRepresentation().and_then(|image| NSBitmapImageRep::imageRepWithData(&image));
            // SAFETY: a PNG takes no properties.
            let png = bitmap.and_then(|bitmap| unsafe {
                bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
            });
            if let Some(png) = png {
                take(png.to_vec());
            }
        });
        // SAFETY: both are made and used on the main thread, and WebKit keeps the block until it has called it.
        unsafe {
            let how = WKSnapshotConfiguration::new(main);
            how.setSnapshotWidth(Some(&NSNumber::new_f64(WIDTH)));
            page.webview().takeSnapshotWithConfiguration_completionHandler(Some(&how), &taken);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod others {
    use wry::WebView;

    pub fn round(_: &WebView) {}

    pub fn dim(_: &WebView, _: f32) {}

    pub fn picture(_: &WebView, _: impl Fn(Vec<u8>) + 'static) {}
}
