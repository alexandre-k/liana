pub mod descriptors;
pub mod label;
pub mod random;
pub mod signer;
pub mod spend;
#[cfg(any(test, feature = "test-utils"))]
pub mod temp_dir;
pub mod transaction;

pub use bip39;
pub use getrandom;
pub use miniscript;

// Browser build: files, clock and process id that work there, under std's name (web/platform/std).
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
extern crate liana_web_std as std;
