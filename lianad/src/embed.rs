//! Run the Liana daemon logic without threads or a JSONRPC server.
//!
//! [`DaemonHandle::start`](crate::DaemonHandle::start) spawns a poller thread and may spawn a
//! JSONRPC server thread. Neither is possible in a WebAssembly environment such as a browser.
//! This module exposes the very same [`DaemonControl`] (and therefore the very same commands for
//! creating, updating, signing-related and broadcasting transactions) but lets the caller drive
//! the polling of the Bitcoin backend, for instance from a timer.
//!
//! It also exposes the Bitcoin backend and database traits so a caller can provide their own
//! Bitcoin backend (for instance one based on BIP157/158 compact block filters).
//!
//! This module only adds entry points: it does not change any logic of the daemon. It is only
//! compiled with the `embed` feature.

pub use crate::bitcoin::{
    BitcoinInterface, Block, BlockChainTip, BlockInfo, Coin, MempoolEntry, MempoolEntryFees,
    SyncProgress, UTxO, UTxOAddress,
};
pub use crate::database::{DatabaseConnection, DatabaseInterface};

use crate::{bitcoin::poller::looper, config::Config, setup_sqlite, DaemonControl, StartupError};

use std::sync::{self, mpsc};

use liana::descriptors;
use miniscript::bitcoin::secp256k1;

/// A Liana daemon whose Bitcoin backend is polled by the caller through [`EmbeddedDaemon::poll`].
pub struct EmbeddedDaemon {
    control: DaemonControl,
    bit: sync::Arc<sync::Mutex<dyn BitcoinInterface>>,
    db: sync::Arc<sync::Mutex<dyn DatabaseInterface>>,
    secp: secp256k1::Secp256k1<secp256k1::VerifyOnly>,
    // The receive and change descriptors (in this order).
    descs: [descriptors::SinglePathLianaDesc; 2],
    synced: bool,
}

impl EmbeddedDaemon {
    /// Start the daemon with the given Bitcoin backend and the default (SQLite) database, stored
    /// in the data directory set in `config`.
    ///
    /// No thread is started. Call [`EmbeddedDaemon::poll`] regularly to update the wallet state.
    pub fn start(
        config: Config,
        bitcoin: impl BitcoinInterface + 'static,
    ) -> Result<Self, StartupError> {
        let secp = secp256k1::Secp256k1::verification_only();

        // Same data directory handling as `DaemonHandle::start`.
        let data_dir = config
            .data_directory()
            .ok_or(StartupError::DefaultDataDirNotFound)?;
        let fresh_data_dir = !data_dir.exists() || !data_dir.sqlite_db_file_path().exists();
        if !data_dir.exists() {
            data_dir
                .init()
                .map_err(|e| StartupError::DatadirCreation(data_dir.path().to_path_buf(), e))?;
        }
        let sqlite = setup_sqlite(&config, &data_dir, fresh_data_dir, &secp, &None)?;

        Ok(Self::start_with_db(config, bitcoin, sqlite))
    }

    /// Start the daemon with the given Bitcoin backend and database.
    pub fn start_with_db(
        config: Config,
        bitcoin: impl BitcoinInterface + 'static,
        db: impl DatabaseInterface + 'static,
    ) -> Self {
        let secp = secp256k1::Secp256k1::verification_only();
        let bit = sync::Arc::from(sync::Mutex::from(bitcoin))
            as sync::Arc<sync::Mutex<dyn BitcoinInterface>>;
        let db =
            sync::Arc::from(sync::Mutex::from(db)) as sync::Arc<sync::Mutex<dyn DatabaseInterface>>;
        let descs = [
            config.main_descriptor.receive_descriptor().clone(),
            config.main_descriptor.change_descriptor().clone(),
        ];

        // On first startup the tip may be NULL. Make sure it's set as the poller relies on it.
        looper::maybe_initialize_tip(&bit, &db);

        // There is no poller thread to receive messages. The receiver is dropped right away so
        // that commands asking for an immediate poll (such as `broadcast_spend`) don't wait for
        // an answer. The caller is expected to call `poll` after such commands.
        let (poller_sender, _) = mpsc::sync_channel(0);
        let control =
            DaemonControl::new(config, bit.clone(), poller_sender, db.clone(), secp.clone());

        EmbeddedDaemon {
            control,
            bit,
            db,
            secp,
            descs,
            synced: false,
        }
    }

    /// The API to the daemon, the same one used by the GUI and the JSONRPC server.
    pub fn control(&self) -> &DaemonControl {
        &self.control
    }

    /// A mutable reference to the API to the daemon, needed by some commands such as
    /// `start_rescan`.
    pub fn control_mut(&mut self) -> &mut DaemonControl {
        &mut self.control
    }

    /// Update the wallet state from the Bitcoin backend, as the poller thread would do on every
    /// poll interval. Does nothing until the Bitcoin backend reports it is synced.
    ///
    /// Returns whether the backend was synced and the poll was performed.
    pub fn poll(&mut self) -> bool {
        if !self.synced {
            let progress = self.bit.sync_progress();
            self.synced = progress.is_complete();
            if !self.synced {
                log::info!(
                    "Block chain synchronization progress: {:.2}% ({} blocks / {} headers)",
                    progress.rounded_up_progress() * 100.0,
                    progress.blocks,
                    progress.headers
                );
                return false;
            }
        }
        looper::poll(&mut self.bit, &self.db, &self.secp, &self.descs);
        true
    }

    /// Answer one JSON-RPC 2.0 request, serialized as JSON, exactly like the daemon's JSON-RPC
    /// server does (same methods, same parameters, same errors). Returns the serialized response.
    pub fn handle_json_rpc(&mut self, request: &str) -> String {
        use crate::jsonrpc::{api, rpc};
        let response = match serde_json::from_str::<rpc::Request>(request) {
            Ok(req) => {
                let id = req.id.clone();
                api::handle_request(&mut self.control, req)
                    .unwrap_or_else(|e| rpc::Response::error(id, e))
            }
            Err(e) => {
                return serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": serde_json::Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") },
                })
                .to_string()
            }
        };
        serde_json::to_string(&response).expect("Responses always serialize")
    }
}
