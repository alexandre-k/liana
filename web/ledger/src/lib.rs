//! Ledger signing for Liana in the browser.
//!
//! iOS browsers have no USB access and Ledger devices have no camera, so this path is for
//! browsers with WebUSB (Chrome on Android, desktop Chrome and Edge). QR signing stays the path
//! for iPhone.
//!
//! What is reused unchanged:
//! - Ledger's own Bitcoin client, `ledger_bitcoin_client` 0.6.2, the same crate and version that
//!   desktop Liana uses through `async-hwi`. It implements the whole device protocol: wallet
//!   policy registration, PSBT signing, address display.
//! - The PSBT itself is created and later stored by upstream `lianad` (`create_spend`,
//!   `update_spend`), in the wallet core.
//!
//! What is new here is only the transport: [`framing`] splits APDUs into the 64-byte packets
//! Ledger devices expect, and `webusb` (browser only) moves those packets over WebUSB.
//! [`signer`] holds the thin glue `async-hwi` provides on desktop, kept line for line where
//! possible: building the wallet policy from the descriptor and putting signatures in the PSBT.
//! `async-hwi` itself can't be used because its Ledger support pulls in `hidapi`, a native
//! library.

pub mod framing;
pub mod signer;
#[cfg(target_arch = "wasm32")]
pub mod webusb;

pub use ledger_bitcoin_client;
