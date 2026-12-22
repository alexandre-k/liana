//! Browser version of [`super::embedded`]: the daemon (`lianad`) runs in a Web Worker and
//! this forwards every call to it as a JSON-RPC request, with the same methods and parameters
//! as the external daemon client in [`super::client`]. On the worker side the requests are
//! answered by `lianad::embed::EmbeddedDaemon::handle_json_rpc`, which uses the daemon's own
//! JSON-RPC handler. Keep the methods below in sync with `client/mod.rs`.
//!
//! The web front end connects the worker with [`set_transport`] before the GUI starts.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::future::Future;
use std::iter::FromIterator;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};

use async_trait::async_trait;
use lianad::{
    bip329::Labels,
    commands::{
        CheckRbfResult, CoinStatus, CreateRecoveryResult, CreateRecoveryWarning,
        GetLabelsBip329Result, LabelItem, UpdateDerivIndexesResult,
    },
    config::Config,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::json;

use liana::miniscript::bitcoin::{
    address, bip32::ChildNumber, psbt::Psbt, Address, Network, OutPoint, Txid,
};

use super::client::jsonrpc::{Error as RpcClientError, Response};
use super::{model::*, node, Daemon, DaemonBackend, DaemonError};
use crate::dir::LianaDirectory;

/// What the worker is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerCall {
    /// Start the daemon. The body is the daemon configuration, as TOML.
    Start,
    /// Stop the daemon. The body is empty.
    Stop,
    /// Answer a JSON-RPC request. The body is the request.
    Rpc,
}

/// Sends a call to the worker and resolves with its answer.
pub type Transport =
    Box<dyn Fn(WorkerCall, String) -> Pin<Box<dyn Future<Output = Result<String, String>>>>>;

thread_local! {
    static TRANSPORT: RefCell<Option<Transport>> = const { RefCell::new(None) };
}

/// Connect the daemon worker. Must be called before the GUI starts a wallet.
pub fn set_transport(transport: Transport) {
    TRANSPORT.with(|t| *t.borrow_mut() = Some(transport));
}

/// Posts the call to the worker right away, and returns a future for its answer.
fn send(call: WorkerCall, body: String) -> impl Future<Output = Result<String, DaemonError>> {
    let future = TRANSPORT.with(|t| t.borrow().as_ref().map(|send| send(call, body)));
    async move {
        match future {
            Some(future) => future
                .await
                .map_err(|e| DaemonError::RpcSocket(None, format!("worker: {e}"))),
            None => Err(DaemonError::RpcSocket(
                None,
                "The daemon worker is not connected".to_string(),
            )),
        }
    }
}

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

pub struct EmbeddedDaemon {
    config: Config,
}

impl EmbeddedDaemon {
    /// Ask the worker to start the daemon. Errors at start up are returned by the next call.
    pub fn start(config: Config) -> Result<EmbeddedDaemon, DaemonError> {
        let toml = toml::to_string(&config).map_err(|e| DaemonError::Unexpected(e.to_string()))?;
        // Post the start request now, so that the worker gets it before any other call.
        let answer = send(WorkerCall::Start, toml);
        wasm_bindgen_futures::spawn_local(async move {
            if let Err(e) = answer.await {
                tracing::error!("Failed to start the daemon: {}", e);
            }
        });
        Ok(Self { config })
    }

    /// Generic call function for RPC calls.
    async fn call<T: Serialize + Debug, U: DeserializeOwned + Debug>(
        &self,
        method: &str,
        params: Option<T>,
    ) -> Result<U, DaemonError> {
        tracing::info!("{}", method);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let request = json!({ "jsonrpc": "2.0", "method": method, "params": params, "id": id });
        let answer = send(WorkerCall::Rpc, request.to_string()).await?;
        let response: Response<U> = serde_json::from_str(&answer)
            .map_err(|e| DaemonError::from(RpcClientError::from(e)))?;
        if response.id != id {
            return Err(RpcClientError::NonceMismatch.into());
        }
        response.into_result().map_err(|e| {
            tracing::error!("method {} failed: {:?}", method, e);
            e.into()
        })
    }
}

impl std::fmt::Debug for EmbeddedDaemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerDaemon").finish()
    }
}

#[async_trait(?Send)]
impl Daemon for EmbeddedDaemon {
    fn backend(&self) -> DaemonBackend {
        let node_type = self
            .config
            .bitcoin_backend
            .as_ref()
            .map(node::NodeType::from);
        DaemonBackend::EmbeddedLianad(node_type)
    }

    fn config(&self) -> Option<&Config> {
        Some(&self.config)
    }

    async fn is_alive(
        &self,
        _datadir: &LianaDirectory,
        _network: Network,
    ) -> Result<(), DaemonError> {
        Ok(())
    }

    async fn stop(&self) -> Result<(), DaemonError> {
        send(WorkerCall::Stop, String::new()).await.map(|_| ())
    }

    async fn get_info(&self) -> Result<GetInfoResult, DaemonError> {
        self.call("getinfo", Option::<()>::None).await
    }

    async fn get_new_address(&self) -> Result<GetAddressResult, DaemonError> {
        self.call("getnewaddress", Option::<()>::None).await
    }

    async fn list_revealed_addresses(
        &self,
        is_change: bool,
        exclude_used: bool,
        limit: usize,
        start_index: Option<ChildNumber>,
    ) -> Result<ListRevealedAddressesResult, DaemonError> {
        self.call(
            "listrevealedaddresses",
            Some(vec![
                json!(is_change),
                json!(exclude_used),
                json!(limit),
                json!(start_index),
            ]),
        )
        .await
    }

    async fn update_deriv_indexes(
        &self,
        receive: Option<u32>,
        change: Option<u32>,
    ) -> Result<UpdateDerivIndexesResult, DaemonError> {
        // Without indexes the command changes nothing and returns the current ones, but
        // lianad's JSON-RPC handler refuses such a call: read them from `getinfo` instead.
        if receive.is_none() && change.is_none() {
            let info = self.get_info().await?;
            return Ok(UpdateDerivIndexesResult {
                receive: info.receive_index,
                change: info.change_index,
            });
        }
        // Named parameters, leaving out the missing one: lianad's handler rejects a `null`
        // index (the desktop client sends `[receive, change]` with nulls, which it refuses).
        let mut params = serde_json::Map::new();
        if let Some(receive) = receive {
            params.insert("receive".to_string(), json!(receive));
        }
        if let Some(change) = change {
            params.insert("change".to_string(), json!(change));
        }
        self.call("updatederivationindexes", Some(params)).await
    }

    async fn list_coins(
        &self,
        statuses: &[CoinStatus],
        outpoints: &[OutPoint],
    ) -> Result<ListCoinsResult, DaemonError> {
        self.call(
            "listcoins",
            Some(vec![
                json!(statuses.iter().map(|s| s.to_arg()).collect::<Vec<&str>>()),
                json!(outpoints),
            ]),
        )
        .await
    }

    async fn list_spend_txs(&self) -> Result<ListSpendResult, DaemonError> {
        self.call("listspendtxs", Option::<()>::None).await
    }

    async fn create_spend_tx(
        &self,
        coins_outpoints: &[OutPoint],
        destinations: &HashMap<Address<address::NetworkUnchecked>, u64>,
        feerate_vb: u64,
        change_address: Option<Address<address::NetworkUnchecked>>,
    ) -> Result<CreateSpendResult, DaemonError> {
        let mut input = vec![
            json!(destinations),
            json!(coins_outpoints),
            json!(feerate_vb),
        ];
        if let Some(change_address) = change_address {
            input.push(json!(change_address));
        }
        self.call("createspend", Some(input)).await
    }

    async fn rbf_psbt(
        &self,
        txid: &Txid,
        is_cancel: bool,
        feerate_vb: Option<u64>,
    ) -> Result<CreateSpendResult, DaemonError> {
        let mut input = vec![json!(txid.to_string()), json!(is_cancel)];
        if let Some(feerate_vb) = feerate_vb {
            input.push(json!(feerate_vb));
        }
        self.call("rbfpsbt", Some(input)).await
    }

    async fn update_spend_tx(&self, psbt: &Psbt) -> Result<(), DaemonError> {
        let _res: serde_json::Value = self
            .call("updatespend", Some(vec![psbt.to_string()]))
            .await?;
        Ok(())
    }

    async fn delete_spend_tx(&self, txid: &Txid) -> Result<(), DaemonError> {
        let _res: serde_json::Value = self
            .call("delspendtx", Some(vec![txid.to_string()]))
            .await?;
        Ok(())
    }

    async fn broadcast_spend_tx(&self, txid: &Txid) -> Result<(), DaemonError> {
        let _res: serde_json::Value = self
            .call("broadcastspend", Some(vec![txid.to_string()]))
            .await?;
        Ok(())
    }

    async fn start_rescan(&self, t: u32) -> Result<(), DaemonError> {
        let _res: serde_json::Value = self.call("startrescan", Some(vec![t])).await?;
        Ok(())
    }

    async fn list_confirmed_txs(
        &self,
        start: u32,
        end: u32,
        limit: u64,
    ) -> Result<ListTransactionsResult, DaemonError> {
        self.call(
            "listconfirmed",
            Some(vec![json!(start), json!(end), json!(limit)]),
        )
        .await
    }

    async fn list_txs(&self, txids: &[Txid]) -> Result<ListTransactionsResult, DaemonError> {
        self.call("listtransactions", Some(vec![txids])).await
    }

    async fn check_rbf(&self, txid: Txid) -> Result<CheckRbfResult, DaemonError> {
        self.call("checkrbf", Some(vec![json!(txid.to_string())]))
            .await
    }

    async fn create_recovery(
        &self,
        address: Address<address::NetworkUnchecked>,
        coins_outpoints: &[OutPoint],
        feerate_vb: u64,
        sequence: Option<u16>,
    ) -> Result<(Psbt, Vec<CreateRecoveryWarning>), DaemonError> {
        let mut params = serde_json::Map::new();
        params.insert("address".to_string(), json!(address));
        params.insert("outpoints".to_string(), json!(coins_outpoints));
        params.insert("feerate".to_string(), json!(feerate_vb));
        if let Some(sequence) = sequence {
            params.insert("timelock".to_string(), json!(sequence));
        }
        let res: CreateRecoveryResult = self.call("createrecovery", Some(params)).await?;
        Ok((res.psbt, res.warnings))
    }

    async fn get_labels(
        &self,
        items: &HashSet<LabelItem>,
    ) -> Result<HashMap<String, String>, DaemonError> {
        let items = items.iter().map(|a| a.to_string()).collect::<Vec<String>>();
        let res: GetLabelsResult = self.call("getlabels", Some(vec![items])).await?;
        Ok(res.labels)
    }

    async fn update_labels(
        &self,
        items: &HashMap<LabelItem, Option<String>>,
    ) -> Result<(), DaemonError> {
        let labels: HashMap<String, Option<String>> =
            HashMap::from_iter(items.iter().map(|(a, l)| (a.to_string(), l.clone())));
        let _res: serde_json::Value = self.call("updatelabels", Some(vec![labels])).await?;
        Ok(())
    }

    async fn get_labels_bip329(&self, offset: u32, limit: u32) -> Result<Labels, DaemonError> {
        let res: GetLabelsBip329Result = self
            .call("getlabelsbip329", Some(vec![json!(offset), json!(limit)]))
            .await?;
        Ok(res.labels)
    }
}
