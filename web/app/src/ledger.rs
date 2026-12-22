//! Ledger devices over WebUSB for Liana's signing device screens (see `liana_gui::hw::web`).
//!
//! The browser only lets a site use a USB device after the user picked it in a browser prompt,
//! which needs a click: `static/ledger.js` shows a "Connect a Ledger" button for that. From then
//! on, Liana's own device polling finds it here.

use iced::futures::{future::LocalBoxFuture, FutureExt};
use liana_gui::hw::web::{set_ledger_source, BoxedTransport, LedgerSource};
use liana_web_ledger::webusb::WebUsbTransport;

struct WebUsbLedgers;

impl LedgerSource for WebUsbLedgers {
    fn list(&self) -> LocalBoxFuture<'static, Vec<String>> {
        async { WebUsbTransport::connected_ids().await.unwrap_or_default() }.boxed_local()
    }

    fn open(&self, id: String) -> LocalBoxFuture<'static, Result<BoxedTransport, String>> {
        async move {
            WebUsbTransport::open_id(&id)
                .await
                .map(|t| BoxedTransport(Box::new(t)))
                .map_err(|e| format!("{e:?}"))
        }
        .boxed_local()
    }
}

/// Let Liana find Ledger devices, in browsers that have WebUSB.
pub fn init() {
    if WebUsbTransport::is_supported() {
        set_ledger_source(WebUsbLedgers);
    }
}
