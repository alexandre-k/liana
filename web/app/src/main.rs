//! Liana's own desktop GUI (`liana-gui`), started in a browser tab.
//!
//! This mirrors `liana-gui/src/main.rs`; only the parts a browser can't do (command line
//! arguments, process panic hook, window size file) are left out.

use liana::miniscript::bitcoin::Network;
use std::time::Duration;

use iced::{Subscription, Task};
use liana_gui::{
    dir::LianaDirectory,
    gui::{Config, LianaGUI},
    window::{create_app_settings, create_window_settings},
    VERSION,
};
use liana_ui::{theme, widget::Element};

mod ledger;
mod textbridge;
mod worker;

type GuiMessage = liana_gui::gui::Message<liana_gui::installer::Message>;

/// Liana's GUI, plus the bridge for text fields (see [`textbridge`]).
struct WebApp {
    gui: LianaGUI,
}

// Same as upstream's own message type.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
enum Message {
    Gui(GuiMessage),
    ScanTextFields,
    TextFields(textbridge::Fields),
}

impl WebApp {
    fn new(config: Config) -> (Self, Task<Message>) {
        let (gui, task) = LianaGUI::new((config, None, VERSION));
        (WebApp { gui }, task.map(Message::Gui))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Gui(message) => Task::batch([
                self.gui.update(message).map(Message::Gui),
                textbridge::scan().map(Message::TextFields),
            ]),
            Message::ScanTextFields => textbridge::scan().map(Message::TextFields),
            Message::TextFields(fields) => {
                textbridge::publish(&fields, self.scale_factor());
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        self.gui.view().map(Message::Gui)
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            self.gui.subscription().map(Message::Gui),
            iced::time::every(Duration::from_millis(500)).map(|_| Message::ScanTextFields),
        ])
    }

    fn title(&self) -> String {
        self.gui.title()
    }

    fn scale_factor(&self) -> f32 {
        self.gui.scale_factor() * phone_scale()
    }
}

/// Root of the browser's virtual file system (see `liana_gui::compat`).
const DATADIR: &str = "/liana";

/// Liana's screens are laid out for desktop windows. On phones, draw them a bit smaller so that
/// they get at least this many logical pixels of width, without going below `MIN_SCALE`.
const PHONE_LOGICAL_WIDTH: f32 = 480.0;
const MIN_SCALE: f32 = 0.75;

fn phone_scale() -> f32 {
    let width = web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|w| w.as_f64())
        .unwrap_or(1000.0) as f32;
    (width / PHONE_LOGICAL_WIDTH).clamp(MIN_SCALE, 1.0)
}

/// The network to open first, from `<meta name="liana-network" content="...">` in index.html
/// ("bitcoin", "signet", "testnet", "testnet4" or "regtest"), set to match the node the app is
/// deployed with. Without it, Liana's own default applies (Bitcoin mainnet, or a network that
/// already has a wallet), and the user can still switch networks in the launcher.
fn configured_network() -> Option<Network> {
    let content = web_sys::window()?
        .document()?
        .query_selector("meta[name=liana-network]")
        .ok()??
        .get_attribute("content")?;
    match content.trim().parse() {
        Ok(network) => Some(network),
        Err(e) => {
            log::error!("Ignoring the liana-network meta tag '{content}': {e}");
            None
        }
    }
}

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
    ledger::init();
    if let Err(e) = worker::connect() {
        log::error!("Failed to start the daemon worker: {e:?}");
    }

    let config = Config::new(
        LianaDirectory::new(DATADIR.into()),
        configured_network(),
        "Liana".into(),
    );
    let settings = create_app_settings("Liana");
    let window_settings = create_window_settings("Liana", iced::Size::new(1000.0, 650.0));

    iced::application(
        move || WebApp::new(config.clone()),
        WebApp::update,
        WebApp::view,
    )
    .title(WebApp::title)
    .theme(|_: &_| theme::Theme::default())
    .scale_factor(WebApp::scale_factor)
    .subscription(WebApp::subscription)
    .settings(settings)
    .antialiasing(true)
    .window(window_settings)
    .run()
}
