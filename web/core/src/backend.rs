//! Which Bitcoin backend the daemon uses in the browser.

use lianad::config::Config;

use crate::cbf::{CompactFilters, Handle};
use crate::http::HostHttp;

/// The backend for this configuration: compact block filters from the user's node, through the
/// host's HTTP client. Also returns a handle to drive its scanning.
pub fn from_config(config: &Config) -> Result<(CompactFilters, Handle), String> {
    let data_dir = config
        .data_directory()
        .ok_or_else(|| "No data directory in the configuration".to_string())?;
    let backend = CompactFilters::new(
        Box::new(HostHttp),
        config.bitcoin_config.network,
        &config.main_descriptor,
        Some(data_dir.path().join("compact_filters.json")),
    );
    let handle = backend.handle();
    Ok((backend, handle))
}
