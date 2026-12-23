//! The window: sessions on the left, tabs on top, and panes as tiles.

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
pub mod tiles;
mod workspace;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use casterm_proto::paths;
use gpui_kit::component::ActiveTheme;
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
        commands::bind(&config, cx);
        cx.set_global(TextScale::default());
        cx.set_global(config.clone());
        let hub = cx.new(Hub::new);
        cx.set_global(AskThroughHub(hub.clone()));
        theme::apply(&config, None, &hub, cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        watch_config(&hub, cx);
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
            window.on_window_should_close(cx, |_, cx| {
                // The daemon keeps every program, so closing the window loses nothing.
                cx.quit();
                true
            });
            cx.new(|cx| Workspace::new(hub, folder, window, cx))
        })
        .detach_and_log_err(cx);
    });
    Ok(())
}

/// Takes up `config.toml` as soon as it changes.
fn watch_config(hub: &Entity<Hub>, cx: &mut App) {
    let hub = hub.clone();
    crate::watch::watch(vec![paths::home()], Duration::from_millis(100), cx, move |changed, cx| {
        if !changed.iter().any(|path| path.ends_with("config.toml")) {
            return;
        }
        match Config::load() {
            Ok(config) => {
                commands::bind(&config, cx);
                cx.set_global(config.clone());
                theme::apply(&config, None, &hub, cx);
                cx.refresh_windows();
            }
            Err(error) => hub.update(cx, |_, cx| cx.emit(hub::HubEvent::Failed(error))),
        }
    })
    .detach();
}

pub use sidebar::elapsed;

/// The text size of the window's own words.
pub fn interface_size(cx: &App) -> Pixels {
    cx.theme().font_size
}

/// Asks the user for a line of text over the window, and does something with it.
pub fn ask_for_text(
    title: String,
    text: String,
    window: &mut Window,
    cx: &mut App,
    act: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let (hub, act) = (cx.global::<AskThroughHub>().0.clone(), std::rc::Rc::new(act));
    window.defer(cx, move |_, cx| {
        hub.update(cx, |_, cx| cx.emit(hub::HubEvent::AskText { title, text, act }));
    });
}

struct AskThroughHub(Entity<Hub>);

impl Global for AskThroughHub {}
