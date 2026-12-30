//! Browsers: Ledger devices over WebUSB, provided by the web front end (see web/app). The devices
//! themselves are handled by the same code as on desktop (`handle_ledger_device`).

use std::{cell::RefCell, rc::Rc};

use async_hwi::ledger;
use iced::futures::{future::LocalBoxFuture, SinkExt, Stream};
use ledger_bitcoin_client::apdu::{APDUCommand, StatusWord};
use tracing::{debug, warn};

use super::{
    handle_ledger_device, ConnectedList, HardwareWallet, HardwareWalletMessage, State,
    UnsupportedReason,
};

/// A Ledger transport (WebUSB).
pub type Transport = Box<dyn async_hwi::ledger::Transport<Error = String> + Send + Sync>;

pub struct BoxedTransport(pub Transport);

// async-hwi's own `Send` flavour, not the one this crate uses in browsers.
#[liana_web_std::web::async_trait]
impl async_hwi::ledger::Transport for BoxedTransport {
    type Error = String;
    async fn exchange(&self, cmd: &APDUCommand) -> Result<(StatusWord, Vec<u8>), String> {
        self.0.exchange(cmd).await
    }
}

/// Where Ledger devices come from in the browser.
pub trait LedgerSource {
    /// Ids of the devices plugged in that the site may use.
    fn list(&self) -> LocalBoxFuture<'static, Vec<String>>;
    /// Open the device with this id.
    fn open(&self, id: String) -> LocalBoxFuture<'static, Result<BoxedTransport, String>>;
}

thread_local! {
    static SOURCE: RefCell<Option<Rc<dyn LedgerSource>>> = const { RefCell::new(None) };
}

pub fn set_ledger_source(source: impl LedgerSource + 'static) {
    SOURCE.with(|s| *s.borrow_mut() = Some(Rc::new(source)));
}

fn source() -> Option<Rc<dyn LedgerSource>> {
    SOURCE.with(|s| s.borrow().clone())
}

/// The browser's `refresh`: Ledger devices from [`LedgerSource`].
pub(super) fn refresh(mut state: State) -> impl Stream<Item = HardwareWalletMessage> {
    type Sender = iced::futures::channel::mpsc::Sender<HardwareWalletMessage>;
    iced::stream::channel(100, move |mut output: Sender| async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let Some(source) = source() else {
                continue;
            };
            let mut hws: Vec<HardwareWallet> = Vec::new();
            let mut still: Vec<String> = Vec::new();
            for id in source.list().await {
                if state.connected_supported_hws.contains(&id) {
                    still.push(id);
                    continue;
                }
                match source.open(id.clone()).await {
                    Ok(transport) => match handle_ledger_device(
                        id,
                        ledger::Ledger::new(transport),
                        state.wallet.as_ref().map(|w| w.as_ref()),
                        &state.keys_aliases,
                    )
                    .await
                    {
                        Ok(hw) => hws.push(hw),
                        Err(e) => warn!("{:?}", e),
                    },
                    Err(e) => debug!("Opening {}: {}", id, e),
                }
            }

            // Same as on desktop, below.
            if let Some(wallet) = &state.wallet {
                let wallet_keys = wallet.descriptor_keys();
                for hw in &mut hws {
                    if let HardwareWallet::Supported {
                        fingerprint,
                        id,
                        kind,
                        version,
                        ..
                    } = &hw
                    {
                        if !wallet_keys.contains(fingerprint) {
                            *hw = HardwareWallet::Unsupported {
                                id: id.clone(),
                                kind: *kind,
                                version: version.clone(),
                                reason: UnsupportedReason::NotPartOfWallet(*fingerprint),
                            };
                        }
                    }
                }
            }
            state.connected_supported_hws = still
                .iter()
                .chain(hws.iter().filter_map(|hw| match hw {
                    HardwareWallet::Locked { id, .. } => Some(id),
                    HardwareWallet::Supported { id, .. } => Some(id),
                    HardwareWallet::Unsupported { .. } => None,
                }))
                .cloned()
                .collect();
            let _ = output
                .send(HardwareWalletMessage::List(ConnectedList {
                    new: hws,
                    still,
                }))
                .await;
        }
    })
}
