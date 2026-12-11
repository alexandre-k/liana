//! Liana's own desktop GUI (`liana-gui`), started in a browser tab.
//!
//! This mirrors `liana-gui/src/main.rs`; only the parts a browser can't do (command line
//! arguments, process panic hook, window size file) are left out.

use liana::miniscript::bitcoin::Network;
use liana_gui::{
    dir::LianaDirectory,
    gui::{Config, LianaGUI},
    window::{create_app_settings, create_window_settings},
    VERSION,
};
use liana_ui::theme;

mod worker;

/// Root of the browser's virtual file system (see `liana_gui::compat`).
const DATADIR: &str = "/liana";

fn main() -> iced::Result {
    console_error_panic_hook::set_once();
    let _ = console_log::init_with_level(log::Level::Warn);
    // liana-gui logs through `tracing`; its file logger is unavailable in browsers.
    tracing_wasm::set_as_global_default_with_config(
        tracing_wasm::WASMLayerConfigBuilder::new()
            .set_max_level(tracing::Level::INFO)
            .build(),
    );
    let _ = rustls::crypto::ring::default_provider().install_default();
    if let Err(e) = worker::connect() {
        log::error!("Failed to start the daemon worker: {e:?}");
    }

    let config = Config::new(
        LianaDirectory::new(DATADIR.into()),
        Some(Network::Signet),
        "Liana".into(),
    );
    let log_level = None;

    let settings = create_app_settings("Liana");
    let window_settings = create_window_settings("Liana", iced::Size::new(1000.0, 650.0));

    iced::application(
        move || LianaGUI::new((config.clone(), log_level, VERSION)),
        LianaGUI::update,
        LianaGUI::view,
    )
    .title(LianaGUI::title)
    .theme(|_: &_| theme::Theme::default())
    .scale_factor(LianaGUI::scale_factor)
    .subscription(LianaGUI::subscription)
    .settings(settings)
    .antialiasing(true)
    .window(window_settings)
    .run()
}
