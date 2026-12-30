//! Browser build only: keep the open wallet's backup synced to a cloud drive.
//!
//! The backup is the one of Settings > Import/export > Export wallet, made by the same upstream
//! code (`Backup::from_app`). This module only decides when to make it, and hands it to the
//! page's cloud drive bridge (`window.lianaCloud`, web/app/static/cloud.js), which uploads it.

use std::{cell::RefCell, collections::HashMap, sync::Arc, time::Instant};

use super::browser_files;
use crate::{
    app::{cache::Cache, config, wallet::Wallet, Config},
    backup::Backup,
    daemon::Daemon,
};

/// At most one backup per wallet in this interval.
const INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Default)]
struct WalletState {
    last_run: Option<Instant>,
    running: bool,
    /// The last backup handed over, without its date, to skip unchanged ones.
    last: Option<String>,
}

thread_local! {
    static STATE: RefCell<HashMap<String, WalletState>> = RefCell::new(HashMap::new());
}

/// Called on every update of an open wallet. Makes a new backup when the last one is older than
/// [`INTERVAL`], and hands it over if it changed.
pub fn poke(cache: &Cache, wallet: &Arc<Wallet>, daemon: &Arc<dyn Daemon + Sync + Send>) {
    if !browser_files::cloud_available() {
        return;
    }
    let id = wallet.id().to_string();
    let due = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let state = s.entry(id.clone()).or_default();
        let due = !state.running && state.last_run.is_none_or(|t| t.elapsed() >= INTERVAL);
        if due {
            state.running = true;
            state.last_run = Some(Instant::now());
        }
        due
    });
    if !due {
        return;
    }
    let network = cache.network;
    let (datadir, wallet, daemon) = (cache.datadir_path.clone(), wallet.clone(), daemon.clone());
    let config = datadir.network_directory(network);
    let config = Config::from_file(&config.path().join(config::DEFAULT_FILE_NAME));
    let config = Arc::new(config.unwrap_or_else(|_| Config::new(false)));
    tokio::spawn(async move {
        let name = wallet
            .alias
            .clone()
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| wallet.name.clone());
        // Backup progress messages are not shown anywhere.
        let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let backup = Backup::from_app(datadir, network, config, wallet, daemon, &sender).await;
        let json = backup.and_then(|backup| {
            let undated = Backup {
                date: None,
                ..backup.clone()
            };
            let undated =
                serde_json::to_string(&undated).map_err(|_| crate::backup::Error::Json)?;
            let json =
                serde_json::to_string_pretty(&backup).map_err(|_| crate::backup::Error::Json)?;
            Ok((undated, json))
        });
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            let state = s.entry(id.clone()).or_default();
            state.running = false;
            match json {
                Ok((undated, json)) => {
                    if state.last.as_ref() != Some(&undated) {
                        state.last = Some(undated);
                        browser_files::cloud_backup_changed(
                            &id,
                            &name,
                            &network.to_string(),
                            &json,
                        );
                    }
                }
                Err(e) => tracing::error!("Wallet backup for the cloud drive failed: {:?}", e),
            }
        });
    });
}
