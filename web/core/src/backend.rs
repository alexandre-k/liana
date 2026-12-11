//! Which Bitcoin backend the daemon uses in the browser.

use lianad::config::Config;
use lianad::embed::BitcoinInterface;

/// The backend for this configuration.
///
/// For now an empty chain (see [`crate::mock::MockChain`]), so that the browser app can be
/// tested end to end; the compact block filters backend replaces it.
pub fn from_config(config: &Config) -> Result<impl BitcoinInterface + 'static, String> {
    let _ = config;
    Ok(crate::mock::MockChain::new(200, 1_700_000_000))
}
