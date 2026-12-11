//! Spike: Liana's own iced components rendered in a browser, to check how iced behaves on
//! iPhone Safari (text input and on-screen keyboard, scrolling, QR rendering, fonts).
//! It shows sample data only and is not wired to a wallet.

use iced::widget::{column, container, qr_code, row, scrollable, text_input, Space};
use iced::{Alignment, Length, Task};
use liana_ui::{
    component::{amount::amount, button, text},
    font, theme,
    widget::Element,
};

#[derive(Debug, Clone)]
enum Message {
    AddressEdited(String),
    ShowReceive,
    Hide,
    FontLoaded,
    ConnectLedger,
    LedgerResult(Result<String, String>),
}

struct Spike {
    address: String,
    qr: Option<qr_code::Data>,
    ledger: Option<Result<String, String>>,
}

const RECEIVE: &str = "tb1qds7ffxxmf3t56f3rum7qdq8lmh3dld2y5egt86qvdpwegenuqnmq2fm2l5";

impl Spike {
    fn new() -> (Self, Task<Message>) {
        let fonts = font::load()
            .into_iter()
            .map(|bytes| iced::font::load(bytes).map(|_| Message::FontLoaded));
        (
            Spike {
                address: String::new(),
                qr: None,
                ledger: None,
            },
            Task::batch(fonts),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ConnectLedger => {
                self.ledger = Some(Ok(
                    "Choose your Ledger in the browser window, then open the Bitcoin app.".into(),
                ));
                return Task::perform(connect_ledger(), Message::LedgerResult);
            }
            Message::LedgerResult(res) => self.ledger = Some(res),
            Message::AddressEdited(a) => self.address = a,
            Message::ShowReceive => self.qr = qr_code::Data::new(RECEIVE.to_uppercase()).ok(),
            Message::Hide => self.qr = None,
            Message::FontLoaded => {}
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let balance = column![
            text::p2_regular("Balance"),
            amount(&bitcoin::Amount::from_sat(1_234_567)),
        ]
        .spacing(4);

        let receive: Element<'_, Message> = match &self.qr {
            Some(qr) => column![
                container(qr_code(qr).cell_size(5)).padding(10),
                text::p2_regular(RECEIVE),
                button::secondary(None, "Hide").on_press(Message::Hide),
            ]
            .spacing(10)
            .align_x(Alignment::Center)
            .into(),
            None => button::primary(None, "Receive")
                .on_press(Message::ShowReceive)
                .into(),
        };

        let send = column![
            text::p1_bold("Send to"),
            text_input("Bitcoin address", &self.address)
                .on_input(Message::AddressEdited)
                .padding(12)
                .size(16),
            text::p2_regular(format!("Typed {} characters", self.address.len())),
        ]
        .spacing(8);

        let ledger = column![
            text::p1_bold("Ledger (USB, Chrome on Android or desktop)"),
            button::secondary(None, "Connect Ledger").on_press(Message::ConnectLedger),
            text::p2_regular(match &self.ledger {
                None if !liana_web_ledger::webusb::WebUsbTransport::is_supported() =>
                    "This browser has no WebUSB (Safari, Firefox, iPhone). Use QR signing."
                        .to_string(),
                None => "Plug in your Ledger and unlock it.".to_string(),
                Some(Ok(msg)) => msg.clone(),
                Some(Err(e)) => format!("Ledger error: {e}"),
            }),
        ]
        .spacing(8);

        let history = (0..40).fold(
            column![text::p1_bold("Transactions")].spacing(12),
            |col, i| {
                col.push(
                    row![
                        text::p2_regular(format!("Payment #{}", 40 - i)),
                        Space::new().width(Length::Fill),
                        amount(&bitcoin::Amount::from_sat(10_000 * (i + 1))),
                    ]
                    .align_y(Alignment::Center),
                )
            },
        );

        scrollable(
            column![
                text::h3("Liana web spike"),
                balance,
                receive,
                send,
                ledger,
                history
            ]
            .spacing(24)
            .padding(20)
            .max_width(600),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

/// Open the Ledger over WebUSB and read its master fingerprint through Ledger's Bitcoin client.
async fn connect_ledger() -> Result<String, String> {
    use liana_web_ledger::{signer::LedgerSigner, webusb::WebUsbTransport};
    let transport = WebUsbTransport::request()
        .await
        .map_err(|e| format!("{e:?}"))?;
    let signer = LedgerSigner::new(transport);
    let fingerprint = signer
        .master_fingerprint()
        .await
        .map_err(|e| format!("{e:?} (is the Bitcoin app open?)"))?;
    Ok(format!(
        "Ledger connected. Master fingerprint: {fingerprint}"
    ))
}

fn main() -> iced::Result {
    console_error_panic_hook::set_once();
    iced::application(Spike::new, Spike::update, Spike::view)
        .title("Liana web spike")
        .theme(|_: &Spike| theme::Theme::default())
        .default_font(font::REGULAR)
        // Spike finding: on high-density screens the UI was drawn with the device pixel ratio
        // applied twice. Compensate until the cause in iced/winit is found.
        .scale_factor(|_: &Spike| {
            let dpr = web_sys::window()
                .map(|w| w.device_pixel_ratio())
                .unwrap_or(1.0);
            if dpr > 1.0 {
                (1.0 / dpr) as f32
            } else {
                1.0
            }
        })
        .run()
}
