//! The window: sessions on the left, tabs on top, and panes as tiles.

mod agents;
pub mod commands;
pub mod config;
pub mod hub;
mod palette;
mod remote;
mod sidebar;
mod status_bar;
mod tab_bar;
pub mod text_scale;
pub mod theme;
mod tiles;
mod workspace;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use casterm_proto::paths;
use gpui_kit::*;

use self::commands::Quit;
use self::config::Config;
use self::hub::Hub;
use self::text_scale::TextScale;
use self::workspace::Workspace;

const FONTS: [&[u8]; 4] = [
    include_bytes!("../../../../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../../../../assets/fonts/JetBrainsMono-Bold.ttf"),
    include_bytes!("../../../../assets/fonts/JetBrainsMono-Italic.ttf"),
    include_bytes!("../../../../assets/fonts/JetBrainsMono-BoldItalic.ttf"),
];

/// Opens the window, on a folder's session when one is given.
pub fn open(folder: Option<PathBuf>) -> Result<()> {
    application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        let fonts = FONTS.map(std::borrow::Cow::Borrowed).to_vec();
        if let Err(error) = cx.text_system().add_fonts(fonts) {
            eprintln!("the built-in font cannot be used: {error}");
        }
        let config = Config::load().unwrap_or_else(|error| {
            eprintln!("{error}");
            Config::default()
        });
        cx.set_app_identity("dev.casterm.Casterm", "Casterm");
        commands::bind(&config, cx);
        cx.set_global(TextScale::default());
        cx.set_global(config.clone());
        Hub::start(cx);
        theme::apply(&config, None, cx);
        watch_config(cx);
        cx.activate(true);

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1440.0), px(900.0)), cx)),
            window_min_size: Some(size(px(640.0), px(400.0))),
            titlebar: Some(TitlebarOptions {
                title: Some("Casterm".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(15.0))),
            }),
            ..WindowOptions::default()
        };
        open_window(options, cx, move |window, cx| {
            let workspace = cx.new(|cx| Workspace::new(folder, window, cx));
            let closing = workspace.clone();
            window.on_window_should_close(cx, move |window, cx| {
                closing.update(cx, |workspace, cx| workspace.quit(window, cx));
                false
            });
            let (handle, quitting) = (window.window_handle(), workspace.clone());
            cx.on_action(move |_: &Quit, cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    quitting.update(cx, |workspace, cx| workspace.quit(window, cx));
                });
            });
            workspace
        })
        .detach_and_log_err(cx);
    });
    Ok(())
}

/// Takes up `config.toml` as soon as it changes.
fn watch_config(cx: &mut App) {
    crate::watch::file(&paths::config(), Duration::from_millis(100), cx, |cx| match Config::load() {
        Ok(config) => {
            commands::bind(&config, cx);
            theme::apply(&config, None, cx);
            cx.set_global(config);
            cx.refresh_windows();
        }
        Err(error) => hub::fail(error, cx),
    })
    .detach();
}
