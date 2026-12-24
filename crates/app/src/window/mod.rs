//! The windows: tabs on top, panes as tiles, and sidebars beside them.

mod above;
mod agents;
pub mod closing;
pub mod commands;
pub mod config;
mod files;
pub mod hub;
pub mod island;
mod kept;
pub mod light;
mod menus;
pub mod motion;
mod places;
mod sessions;
mod sidebar;
pub mod text_scale;
pub mod theme;
pub mod tiles;
mod top;
pub mod windows;
mod workspace;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use casterm_proto::paths;
use gpui_kit::*;

use self::commands::*;
use self::config::Config;
use self::hub::Hub;
use self::text_scale::TextScale;

const FONTS: [&[u8]; 4] = [
    include_bytes!("../../../../assets/fonts/CommitMono-Regular.otf"),
    include_bytes!("../../../../assets/fonts/CommitMono-Bold.otf"),
    include_bytes!("../../../../assets/fonts/CommitMono-Italic.otf"),
    include_bytes!("../../../../assets/fonts/CommitMono-BoldItalic.otf"),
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
        cx.set_global(TextScale::default());
        cx.set_global(config.clone());
        commands::bind(&config, cx);
        menus::show(cx);
        Hub::start(cx);
        theme::apply(&config, None, cx);
        watch_config(cx);
        take_app_commands(cx);
        cx.activate(true);
        windows::start(folder, paths::windows(), cx);
    });
    Ok(())
}

/// Registers what the commands about the app itself do, which count while every window is minimized too.
fn take_app_commands(cx: &mut App) {
    cx.on_action(|_: &NewWindow, cx| windows::open_another(cx));
    cx.on_action(|_: &CloseWindow, cx| windows::close_users(cx));
    cx.on_action(|_: &Quit, cx| windows::quit(cx));
    cx.on_action(|_: &QuitAll, cx| windows::quit_all(cx));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
}

/// Takes up `config.toml` as soon as it changes.
fn watch_config(cx: &mut App) {
    crate::watch::file(&paths::config(), Duration::from_millis(100), cx, |cx| match Config::load() {
        Ok(config) => {
            commands::bind(&config, cx);
            menus::show(cx);
            theme::apply(&config, None, cx);
            cx.set_global(config);
            cx.refresh_windows();
        }
        Err(error) => hub::fail(error, cx),
    })
    .detach();
}
