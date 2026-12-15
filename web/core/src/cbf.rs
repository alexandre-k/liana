//! A Bitcoin backend built on BIP157/158 compact block filters, served by the user's own node
//! through Bitcoin Core's REST interface.
//!
//! It only feeds chain data to the upstream daemon (through [`BitcoinInterface`]), the same way
//! the upstream bitcoind and Electrum backends do. It is modelled on the upstream Electrum
//! backend: the backend keeps the wallet's transactions and a sparse local chain, and the daemon's
//! poller asks it for coins.
//!
//! The node needs `rest=1` and `blockfilterindex=1`. The endpoints used, relative to the node's
//! base URL:
//! - `GET rest/chaininfo.json`
//! - `GET rest/blockhashbyheight/<height>.bin`
//! - `GET rest/headers/<hash>.bin?count=<n>`
//! - `GET rest/blockfilter/basic/<hash>.bin`
//! - `GET rest/block/<hash>.bin`
//! - `GET rest/tx/<txid>.bin` (only to check our own unconfirmed transactions are in the mempool)
//! - `POST broadcast` with the raw transaction as hex: not part of Bitcoin Core's REST interface,
//!   it is a small proxy to `sendrawtransaction` on the server, so that RPC credentials never
//!   reach the browser.
//!
//! Limits of this first version: unconfirmed transactions are only known for the ones broadcast
//! from this wallet (incoming payments show once confirmed), and there is no mempool data for fee
//! bumping (the node rejects a replacement whose fee is too low).

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use liana::descriptors::{LianaDescriptor, SinglePathLianaDesc};
use lianad::embed::{
    BitcoinInterface, Block, BlockChainTip, MempoolEntry, SyncProgress, UTxO, UTxOAddress,
};
use lianad::miniscript::bitcoin::{
    self, bip158::BlockFilter, bip32::ChildNumber, block::Header, consensus, secp256k1, BlockHash,
    Network, OutPoint, ScriptBuf, Transaction, Txid,
};
use serde::{Deserialize, Serialize};

use crate::http::Http;

/// How many addresses past the last used one are watched, on each of the receive and change
/// chains. Same as the stop gap the upstream Electrum backend uses for its full scans.
pub const LOOKAHEAD: u32 = 200;
/// Most headers asked for at once.
const HEADERS_BATCH: u32 = 2000;
/// Recent blocks always kept in the local chain, to find where a reorganization forked.
const RECENT_BLOCKS: i32 = 144;
/// Below the recent blocks, one block every this many is kept.
const SPARSE_INTERVAL: i32 = 1000;
const COINBASE_MATURITY: i32 = 100;
const STATE_VERSION: u32 = 1;
/// Block filters asked for at once, ahead of scanning (see [`Http::prefetch`]): about a day of
/// blocks, so that catching up after a while away, and rescans, aren't one request at a time.
const PREFETCH_WINDOW: usize = 144;

/// A block of the local chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct BlockRef {
    height: i32,
    hash: BlockHash,
    time: u32,
}

impl From<BlockRef> for BlockChainTip {
    fn from(b: BlockRef) -> Self {
        BlockChainTip {
            height: b.height,
            hash: b.hash,
        }
    }
}

impl From<BlockRef> for Block {
    fn from(b: BlockRef) -> Self {
        Block {
            hash: b.hash,
            height: b.height,
            time: b.time,
        }
    }
}

mod tx_hex {
    use super::*;
    use serde::{de::Error, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(tx: &Transaction, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&consensus::encode::serialize_hex(tx))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Transaction, D::Error> {
        let s = String::deserialize(d)?;
        consensus::encode::deserialize_hex(&s).map_err(D::Error::custom)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WalletTx {
    #[serde(with = "tx_hex")]
    tx: Transaction,
    /// The block it was confirmed in, if any.
    block: Option<BlockRef>,
}

/// A rescan of past blocks, asked for by the user.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Rescan {
    start: BlockRef,
    /// The last block scanned.
    cursor: BlockRef,
    /// The tip when the rescan started: it is done once the cursor reaches it.
    end_height: i32,
}

/// What is saved between sessions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    version: u32,
    /// The last block scanned, if any.
    tip: Option<BlockRef>,
    /// A sparse local chain: genesis, recent blocks, one block every [`SPARSE_INTERVAL`] and the
    /// blocks that confirmed wallet transactions.
    chain: BTreeMap<i32, BlockHash>,
    txs: BTreeMap<Txid, WalletTx>,
    rescan: Option<Rescan>,
    /// Highest derivation index seen used on the receive and change chains.
    used: [u32; 2],
}

/// A wallet coin as derived from the wallet transactions.
#[derive(Debug, Clone)]
struct WalletCoin {
    outpoint: OutPoint,
    amount: bitcoin::Amount,
    index: ChildNumber,
    is_change: bool,
    is_immature: bool,
    block: Option<BlockRef>,
    spend: Option<(Txid, Option<BlockRef>)>,
}

#[derive(Debug)]
enum Error {
    NotFound,
    Other(String),
}

impl From<String> for Error {
    fn from(s: String) -> Self {
        Error::Other(s)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::NotFound => write!(f, "Not found"),
            Error::Other(s) => write!(f, "{s}"),
        }
    }
}

#[derive(Deserialize)]
struct ChainInfo {
    chain: String,
    blocks: i32,
    bestblockhash: BlockHash,
}

struct Inner {
    http: Box<dyn Http>,
    network: Network,
    genesis: BlockRef,
    descs: [SinglePathLianaDesc; 2],
    secp: secp256k1::Secp256k1<secp256k1::VerifyOnly>,
    /// Watched scripts, with their derivation index and whether they are change.
    spks: HashMap<ScriptBuf, (ChildNumber, bool)>,
    /// How many scripts are derived on each chain.
    derived: [u32; 2],
    /// Last used derivation indexes according to the daemon's database.
    db_indexes: [u32; 2],
    state: State,
    state_path: Option<PathBuf>,
    dirty: bool,
    /// Best block height of the node, as of the last request.
    best_height: Option<i32>,
    /// Height the current catch up started from, for the progress.
    catchup_from: Option<i32>,
    /// A reorganization not yet reported to the daemon: the last block common to both chains.
    pending_reorg: Option<BlockChainTip>,
    /// Tips handed to the daemon since startup: kept in the local chain, as the daemon refers
    /// to them.
    exposed_tips: HashSet<(i32, BlockHash)>,
    /// Blocks whose filters the host was asked to fetch ahead, not scanned yet.
    prefetched: HashSet<BlockHash>,
}

/// Bitcoin Core's REST path of a block's basic filter.
fn filter_path(hash: &BlockHash) -> String {
    format!("rest/blockfilter/basic/{hash}.bin")
}

/// The compact block filters backend, given to the daemon.
pub struct CompactFilters(Arc<Mutex<Inner>>);

/// A handle to the backend, to drive the scanning from outside the daemon.
#[derive(Clone)]
pub struct Handle(Arc<Mutex<Inner>>);

impl CompactFilters {
    /// A backend for this wallet. `state_path` is where its state is saved, if anywhere.
    pub fn new(
        http: Box<dyn Http>,
        network: Network,
        descriptor: &LianaDescriptor,
        state_path: Option<PathBuf>,
    ) -> Self {
        let genesis_block = bitcoin::constants::genesis_block(network);
        let genesis = BlockRef {
            height: 0,
            hash: genesis_block.block_hash(),
            time: genesis_block.header.time,
        };
        let state = state_path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| match serde_json::from_slice::<State>(&bytes) {
                Ok(s) if s.version == STATE_VERSION => Some(s),
                Ok(_) => None,
                Err(e) => {
                    log::error!("Ignoring unreadable compact filters state: {e}");
                    None
                }
            })
            .unwrap_or_else(|| {
                let mut s = State {
                    version: STATE_VERSION,
                    ..Default::default()
                };
                s.chain.insert(0, genesis.hash);
                s
            });
        let mut inner = Inner {
            http,
            network,
            genesis,
            descs: [
                descriptor.receive_descriptor().clone(),
                descriptor.change_descriptor().clone(),
            ],
            secp: secp256k1::Secp256k1::verification_only(),
            spks: HashMap::new(),
            derived: [0, 0],
            db_indexes: [0, 0],
            state,
            state_path,
            dirty: false,
            best_height: None,
            catchup_from: None,
            pending_reorg: None,
            exposed_tips: HashSet::new(),
            prefetched: HashSet::new(),
        };
        inner.derive_spks();
        CompactFilters(Arc::new(Mutex::new(inner)))
    }

    pub fn handle(&self) -> Handle {
        Handle(self.0.clone())
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Handle {
    /// Scan new blocks (and blocks being rescanned) for up to about `budget`. Returns whether
    /// there is more to scan.
    pub fn step(&self, budget: Duration) -> Result<bool, String> {
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let res = inner.step(budget).map_err(|e| e.to_string());
        inner.save();
        res
    }

    /// Broadcast a transaction, like the daemon does through [`BitcoinInterface::broadcast_tx`].
    pub fn broadcast_tx(&self, tx: &Transaction) -> Result<(), String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .broadcast(tx)
    }

    /// Whether the first scan reached the node's tip.
    pub fn is_synced(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sync_progress()
            .is_complete()
    }
}

impl Inner {
    // --- Requests to the node. ---

    fn get(&self, path: &str) -> Result<Vec<u8>, Error> {
        match self.http.request("GET", path, &[])? {
            (200, body) => Ok(body),
            (404, _) => Err(Error::NotFound),
            (status, body) => Err(Error::Other(format!(
                "Node answered {status} to {path}: {}",
                String::from_utf8_lossy(&body).trim()
            ))),
        }
    }

    fn get_decoded<T: consensus::Decodable>(&self, path: &str) -> Result<T, Error> {
        let bytes = self.get(path)?;
        consensus::deserialize(&bytes).map_err(|e| Error::Other(format!("{path}: {e}")))
    }

    fn chain_info(&mut self) -> Result<ChainInfo, Error> {
        let bytes = self.get("rest/chaininfo.json")?;
        let info: ChainInfo = serde_json::from_slice(&bytes)
            .map_err(|e| Error::Other(format!("Reading the node's chain info: {e}")))?;
        if info.chain != self.network.to_core_arg() {
            return Err(Error::Other(format!(
                "The node is on {}, the wallet on {}",
                info.chain,
                self.network.to_core_arg()
            )));
        }
        self.best_height = Some(info.blocks);
        Ok(info)
    }

    fn hash_at(&self, height: i32) -> Result<BlockHash, Error> {
        self.get_decoded(&format!("rest/blockhashbyheight/{height}.bin"))
    }

    /// Up to `count` headers of the node's best chain, starting with the block `from`. Empty if
    /// `from` isn't in the best chain anymore.
    fn headers(&self, from: &BlockHash, count: u32) -> Result<Vec<Header>, Error> {
        let bytes = match self.get(&format!("rest/headers/{from}.bin?count={count}")) {
            Ok(bytes) => bytes,
            Err(Error::NotFound) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        bytes
            .chunks(80)
            .map(|c| {
                consensus::deserialize::<Header>(c)
                    .map_err(|e| Error::Other(format!("Reading headers: {e}")))
            })
            .collect()
    }

    fn block_at(&self, height: i32) -> Result<BlockRef, Error> {
        let hash = self.hash_at(height)?;
        let header = self
            .headers(&hash, 1)?
            .pop()
            .ok_or_else(|| Error::Other(format!("No header for block {hash}")))?;
        Ok(BlockRef {
            height,
            hash,
            time: header.time,
        })
    }

    // --- Scripts. ---

    /// Derive scripts up to the lookahead past the last used indexes. Returns whether new ones
    /// were derived.
    fn derive_spks(&mut self) -> bool {
        let mut new = false;
        for chain in 0..2 {
            let target = self.state.used[chain].max(self.db_indexes[chain]) + LOOKAHEAD + 1;
            while self.derived[chain] < target {
                let index = ChildNumber::from_normal_idx(self.derived[chain])
                    .expect("Lookahead stays below hardened indexes");
                let spk = self.descs[chain].derive(index, &self.secp).script_pubkey();
                self.spks.insert(spk, (index, chain == 1));
                self.derived[chain] += 1;
                new = true;
            }
        }
        new
    }

    // --- Local chain. ---

    fn tip(&self) -> BlockRef {
        self.state.tip.unwrap_or(self.genesis)
    }

    fn set_tip(&mut self, tip: BlockRef) {
        self.state.chain.insert(tip.height, tip.hash);
        self.state.tip = Some(tip);
        self.prune_chain();
        self.dirty = true;
    }

    fn prune_chain(&mut self) {
        let tip_height = self.tip().height;
        let keep: HashSet<i32> = self
            .state
            .txs
            .values()
            .filter_map(|t| t.block.map(|b| b.height))
            .chain(self.state.rescan.iter().map(|r| r.start.height))
            .chain(self.state.rescan.iter().map(|r| r.cursor.height))
            .chain(self.exposed_tips.iter().map(|(h, _)| *h))
            .collect();
        self.state.chain.retain(|h, _| {
            *h == 0
                || *h > tip_height - RECENT_BLOCKS
                || h % SPARSE_INTERVAL == 0
                || keep.contains(h)
        });
    }

    /// The highest block of the local chain, at or below `height`, that is still in the node's
    /// best chain.
    fn find_fork(&self, height: i32) -> Result<BlockRef, Error> {
        for (h, hash) in self.state.chain.range(..=height).rev() {
            if *h == 0 {
                return Ok(self.genesis);
            }
            match self.hash_at(*h) {
                Ok(best) if best == *hash => return self.block_at(*h),
                Ok(_) | Err(Error::NotFound) => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(self.genesis)
    }

    /// Our tip isn't in the node's best chain anymore: go back to the last common block.
    fn handle_reorg(&mut self) -> Result<(), Error> {
        let old_tip = self.tip();
        let fork = self.find_fork(old_tip.height)?;
        log::info!(
            "Block chain reorganization: going back from {} at height {} to {} at height {}",
            old_tip.hash,
            old_tip.height,
            fork.hash,
            fork.height
        );
        self.state.chain.retain(|h, _| *h <= fork.height);
        // Transactions confirmed in blocks that were reorganized out may be confirmed again in
        // the new chain, or be back in the mempool: they're unconfirmed until we know.
        for wtx in self.state.txs.values_mut() {
            if wtx.block.map(|b| b.height > fork.height) == Some(true) {
                wtx.block = None;
            }
        }
        if let Some(rescan) = &mut self.state.rescan {
            if rescan.cursor.height > fork.height {
                rescan.cursor = fork;
            }
            if rescan.start.height > fork.height {
                rescan.start = fork;
            }
        }
        self.state.tip = Some(fork);
        self.state.chain.insert(fork.height, fork.hash);
        self.dirty = true;
        let fork_tip = BlockChainTip::from(fork);
        self.pending_reorg = Some(match self.pending_reorg {
            Some(p) if p.height < fork_tip.height => p,
            _ => fork_tip,
        });
        Ok(())
    }

    // --- Scanning. ---

    fn step(&mut self, budget: Duration) -> Result<bool, Error> {
        let started = Instant::now();
        self.derive_spks();
        let info = self.chain_info()?;

        // First start: begin at the node's tip. Past transactions are found by a rescan from
        // the wallet's settings, like with the upstream bitcoind backend.
        if self.state.tip.is_none() {
            let tip = self.block_at(info.blocks)?;
            log::info!("Starting to watch the chain at height {}", tip.height);
            self.set_tip(tip);
        }

        // Catch up with the node's tip.
        loop {
            let tip = self.tip();
            if tip.height >= info.blocks {
                if tip.height > info.blocks || tip.hash != info.bestblockhash {
                    self.handle_reorg()?;
                    continue;
                }
                break;
            }
            if started.elapsed() >= budget {
                return Ok(true);
            }
            if self.catchup_from.is_none() {
                self.catchup_from = Some(tip.height);
            }
            let count = HEADERS_BATCH.min((info.blocks - tip.height) as u32 + 1);
            let headers = self.headers(&tip.hash, count)?;
            if headers.first().map(|h| h.block_hash()) != Some(tip.hash) {
                self.handle_reorg()?;
                continue;
            }
            let mut prev = tip;
            for (i, header) in headers.iter().enumerate().skip(1) {
                if header.prev_blockhash != prev.hash {
                    break;
                }
                if self.prefetch_filters(&headers[i..]) {
                    return Ok(true);
                }
                let block = BlockRef {
                    height: prev.height + 1,
                    hash: header.block_hash(),
                    time: header.time,
                };
                self.scan_block(&block)?;
                self.set_tip(block);
                prev = block;
                if started.elapsed() >= budget {
                    break;
                }
            }
        }
        self.catchup_from = None;

        // Rescan past blocks, if asked to.
        while let Some(rescan) = self.state.rescan.clone() {
            if rescan.cursor.height >= rescan.end_height.min(self.tip().height) {
                log::info!("Rescan done.");
                self.state.rescan = None;
                self.dirty = true;
                break;
            }
            if started.elapsed() >= budget {
                return Ok(true);
            }
            let count = HEADERS_BATCH.min((rescan.end_height - rescan.cursor.height) as u32 + 1);
            let headers = self.headers(&rescan.cursor.hash, count)?;
            if headers.first().map(|h| h.block_hash()) != Some(rescan.cursor.hash) {
                // The cursor was reorganized out: start again from the last common block.
                let fork = self.find_fork(rescan.cursor.height)?;
                if let Some(r) = &mut self.state.rescan {
                    r.cursor = fork;
                }
                continue;
            }
            let mut cursor = rescan.cursor;
            for (i, header) in headers.iter().enumerate().skip(1) {
                if header.prev_blockhash != cursor.hash {
                    break;
                }
                if self.prefetch_filters(&headers[i..]) {
                    return Ok(true);
                }
                cursor = BlockRef {
                    height: cursor.height + 1,
                    hash: header.block_hash(),
                    time: header.time,
                };
                self.scan_block(&cursor)?;
                if let Some(r) = &mut self.state.rescan {
                    r.cursor = cursor;
                }
                self.dirty = true;
                if started.elapsed() >= budget {
                    break;
                }
            }
        }

        // Our unconfirmed transactions that left the mempool (replaced, or expired) are dropped.
        let unconfirmed: Vec<Txid> = self
            .state
            .txs
            .iter()
            .filter(|(_, t)| t.block.is_none())
            .map(|(txid, _)| *txid)
            .collect();
        for txid in unconfirmed {
            match self.get(&format!("rest/tx/{txid}.bin")) {
                Ok(_) => {}
                Err(Error::NotFound) => {
                    log::info!("Transaction {txid} is neither confirmed nor in the mempool.");
                    self.remove_with_descendants(&txid);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    /// Before scanning the first of `headers`, the next blocks to scan: unless done already, ask
    /// the host to fetch their filters in parallel. Returns whether it is fetching them: the step
    /// then returns (with more to scan), and the host calls it again once they arrived.
    fn prefetch_filters(&mut self, headers: &[Header]) -> bool {
        let Some(first) = headers.first() else {
            return false;
        };
        if self.prefetched.contains(&first.block_hash()) {
            return false;
        }
        // Left over by a reorganization or a stopped rescan.
        if self.prefetched.len() > 4 * PREFETCH_WINDOW {
            self.prefetched.clear();
        }
        let hashes: Vec<BlockHash> = headers
            .iter()
            .take(PREFETCH_WINDOW)
            .map(|h| h.block_hash())
            .collect();
        let paths: Vec<String> = hashes.iter().map(filter_path).collect();
        if !self.http.prefetch(&paths) {
            return false;
        }
        self.prefetched.extend(hashes);
        true
    }

    /// Check a block's filter against our scripts and add its wallet transactions.
    fn scan_block(&mut self, block_ref: &BlockRef) -> Result<(), Error> {
        self.prefetched.remove(&block_ref.hash);
        // Serialized like in Bitcoin Core: filter type, block hash, then the encoded filter.
        let path = filter_path(&block_ref.hash);
        let bytes = self.get(&path)?;
        let (filter_type, hash, filter): (u8, BlockHash, Vec<u8>) = {
            let mut reader = bytes.as_slice();
            let decode = |r: &mut &[u8]| -> Result<_, consensus::encode::Error> {
                Ok((
                    consensus::Decodable::consensus_decode(r)?,
                    consensus::Decodable::consensus_decode(r)?,
                    consensus::Decodable::consensus_decode(r)?,
                ))
            };
            decode(&mut reader).map_err(|e| Error::Other(format!("{path}: {e}")))?
        };
        if filter_type != 0 || hash != block_ref.hash {
            return Err(Error::Other(format!("{path}: unexpected filter")));
        }
        let filter = BlockFilter::new(&filter);
        let matches = filter
            .match_any(&block_ref.hash, self.spks.keys().map(|s| s.as_bytes()))
            .map_err(|e| Error::Other(format!("Reading the filter of {}: {e}", block_ref.hash)))?;
        if !matches {
            return Ok(());
        }
        let block: bitcoin::Block =
            self.get_decoded(&format!("rest/block/{}.bin", block_ref.hash))?;
        if block.block_hash() != block_ref.hash {
            return Err(Error::Other(format!(
                "The node sent the wrong block for {}",
                block_ref.hash
            )));
        }
        log::debug!(
            "Block {} at height {} matches",
            block_ref.hash,
            block_ref.height
        );
        loop {
            for tx in &block.txdata {
                if self.is_relevant(tx) {
                    self.add_tx(tx.clone(), Some(*block_ref));
                }
            }
            // A transaction may pay to a script we only watch now: look again.
            if !self.derive_spks() {
                break;
            }
        }
        self.state.chain.insert(block_ref.height, block_ref.hash);
        Ok(())
    }

    fn is_relevant(&self, tx: &Transaction) -> bool {
        tx.output
            .iter()
            .any(|o| self.spks.contains_key(&o.script_pubkey))
            || tx.input.iter().any(|i| self.is_ours(&i.previous_output))
    }

    fn is_ours(&self, op: &OutPoint) -> bool {
        self.state
            .txs
            .get(&op.txid)
            .and_then(|t| t.tx.output.get(op.vout as usize))
            .map(|o| self.spks.contains_key(&o.script_pubkey))
            .unwrap_or(false)
    }

    fn add_tx(&mut self, tx: Transaction, block: Option<BlockRef>) {
        let txid = tx.compute_txid();
        // A transaction spending the same coins replaces our unconfirmed ones.
        let spent: HashSet<OutPoint> = tx.input.iter().map(|i| i.previous_output).collect();
        let conflicts: Vec<Txid> = self
            .state
            .txs
            .iter()
            .filter(|(id, t)| {
                **id != txid
                    && t.block.is_none()
                    && t.tx
                        .input
                        .iter()
                        .any(|i| spent.contains(&i.previous_output))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in conflicts {
            log::info!("Transaction {id} was replaced by {txid}.");
            self.remove_with_descendants(&id);
        }
        for out in &tx.output {
            if let Some((index, is_change)) = self.spks.get(&out.script_pubkey) {
                let used = &mut self.state.used[*is_change as usize];
                *used = (*used).max(u32::from(*index));
            }
        }
        let entry = self
            .state
            .txs
            .entry(txid)
            .or_insert(WalletTx { tx, block: None });
        if block.is_some() {
            entry.block = block;
        }
        self.dirty = true;
    }

    /// Remove an unconfirmed transaction and the unconfirmed ones spending its outputs.
    fn remove_with_descendants(&mut self, txid: &Txid) {
        let mut to_remove = vec![*txid];
        while let Some(id) = to_remove.pop() {
            if self.state.txs.remove(&id).is_none() {
                continue;
            }
            to_remove.extend(
                self.state
                    .txs
                    .iter()
                    .filter(|(_, t)| {
                        t.block.is_none() && t.tx.input.iter().any(|i| i.previous_output.txid == id)
                    })
                    .map(|(id, _)| *id),
            );
        }
        self.dirty = true;
    }

    fn save(&mut self) {
        if !self.dirty {
            return;
        }
        let Some(path) = &self.state_path else {
            self.dirty = false;
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let bytes = serde_json::to_vec(&self.state).expect("State always serializes");
        let tmp = path.with_extension("json.tmp");
        match std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path)) {
            Ok(()) => self.dirty = false,
            Err(e) => log::error!("Saving the compact filters state: {e}"),
        }
    }

    // --- Wallet coins, as the daemon sees them. ---

    fn coins(&self, outpoints: Option<&[OutPoint]>) -> HashMap<OutPoint, WalletCoin> {
        let tip_height = self.tip().height;
        let mut spenders: HashMap<OutPoint, (Txid, Option<BlockRef>)> = HashMap::new();
        for (txid, wtx) in &self.state.txs {
            for input in &wtx.tx.input {
                let current = spenders.get(&input.previous_output);
                // Prefer a confirmed spend.
                if current.map(|(_, b)| b.is_none()).unwrap_or(true) {
                    spenders.insert(input.previous_output, (*txid, wtx.block));
                }
            }
        }
        let mut coins = HashMap::new();
        for (txid, wtx) in &self.state.txs {
            for (vout, out) in wtx.tx.output.iter().enumerate() {
                let Some((index, is_change)) = self.spks.get(&out.script_pubkey) else {
                    continue;
                };
                let outpoint = OutPoint::new(*txid, vout as u32);
                if outpoints.map(|ops| !ops.contains(&outpoint)) == Some(true) {
                    continue;
                }
                let is_immature = wtx.tx.is_coinbase()
                    && wtx
                        .block
                        .map(|b| tip_height - b.height < COINBASE_MATURITY)
                        .unwrap_or(true);
                coins.insert(
                    outpoint,
                    WalletCoin {
                        outpoint,
                        amount: out.value,
                        index: *index,
                        is_change: *is_change,
                        is_immature,
                        block: wtx.block,
                        spend: spenders.get(&outpoint).copied(),
                    },
                );
            }
        }
        coins
    }

    fn sync_progress(&self) -> SyncProgress {
        let Some(tip) = self.state.tip else {
            return SyncProgress::new(0.0, 0, 0);
        };
        let blocks = tip.height.max(0) as u64;
        match (self.best_height, self.catchup_from) {
            (Some(best), Some(from)) if best > tip.height => {
                let done = (tip.height - from) as f64 / (best - from).max(1) as f64;
                SyncProgress::new(done.min(0.9999), best as u64, blocks)
            }
            // Up to date, or the node can't be reached: the wallet works with what it knows.
            _ => SyncProgress::new(1.0, blocks, blocks),
        }
    }

    fn broadcast(&mut self, tx: &Transaction) -> Result<(), String> {
        let hex = consensus::encode::serialize_hex(tx);
        match self.http.request("POST", "broadcast", hex.as_bytes())? {
            (200, _) => {
                self.add_tx(tx.clone(), None);
                self.save();
                Ok(())
            }
            (status, body) => Err(format!(
                "The node refused the transaction ({status}): {}",
                String::from_utf8_lossy(&body).trim()
            )),
        }
    }

    fn block_before_date(&self, timestamp: u32) -> Result<BlockRef, Error> {
        if timestamp <= self.genesis.time {
            return Ok(self.genesis);
        }
        // The last block with a time below the timestamp (block times are only roughly ordered).
        let (mut low, mut high) = (0, self.tip().height);
        let mut found = self.genesis;
        while low <= high {
            let mid = low + (high - low) / 2;
            let block = self.block_at(mid)?;
            if block.time < timestamp {
                found = block;
                low = mid + 1;
            } else {
                high = mid - 1;
            }
        }
        Ok(found)
    }
}

impl BitcoinInterface for CompactFilters {
    fn genesis_block_timestamp(&self) -> u32 {
        self.lock().genesis.time
    }

    fn genesis_block(&self) -> BlockChainTip {
        self.lock().genesis.into()
    }

    fn sync_progress(&self) -> SyncProgress {
        self.lock().sync_progress()
    }

    fn chain_tip(&self) -> BlockChainTip {
        let mut inner = self.lock();
        let tip = inner.tip();
        inner.exposed_tips.insert((tip.height, tip.hash));
        tip.into()
    }

    fn tip_time(&self) -> Option<u32> {
        self.lock().state.tip.map(|t| t.time)
    }

    fn is_in_chain(&self, tip: &BlockChainTip) -> bool {
        let inner = self.lock();
        tip.height <= inner.tip().height && inner.state.chain.get(&tip.height) == Some(&tip.hash)
    }

    fn sync_wallet(
        &mut self,
        receive_index: ChildNumber,
        change_index: ChildNumber,
    ) -> Result<Option<BlockChainTip>, String> {
        // The scanning itself is driven from outside (see `Handle::step`), so that it can be
        // done in small steps. Never return an error here: the poller would retry in a loop.
        let mut inner = self.lock();
        inner.db_indexes = [receive_index.into(), change_index.into()];
        inner.derive_spks();
        Ok(inner.pending_reorg.take())
    }

    fn received_coins(
        &self,
        tip: &BlockChainTip,
        _descs: &[liana::descriptors::SinglePathLianaDesc],
    ) -> Vec<UTxO> {
        // Coins either unconfirmed or confirmed after `tip`, like the upstream Electrum backend.
        // The poller discards those it already knows.
        self.lock()
            .coins(None)
            .into_values()
            .filter(|c| c.block.map(|b| b.height > tip.height).unwrap_or(true))
            .map(|c| UTxO {
                outpoint: c.outpoint,
                amount: c.amount,
                block_height: c.block.map(|b| b.height),
                address: UTxOAddress::DerivIndex(c.index, c.is_change),
                is_immature: c.is_immature,
            })
            .collect()
    }

    fn confirmed_coins(
        &self,
        outpoints: &[OutPoint],
    ) -> (Vec<(OutPoint, i32, u32)>, Vec<OutPoint>) {
        let coins = self.lock().coins(Some(outpoints));
        let mut confirmed = Vec::new();
        let mut expired = Vec::new();
        for op in outpoints {
            match coins.get(op) {
                Some(c) => {
                    if let (Some(b), false) = (c.block, c.is_immature) {
                        confirmed.push((*op, b.height, b.time));
                    }
                }
                None => expired.push(*op),
            }
        }
        (confirmed, expired)
    }

    fn spending_coins(&self, outpoints: &[OutPoint]) -> Vec<(OutPoint, Txid)> {
        let coins = self.lock().coins(Some(outpoints));
        outpoints
            .iter()
            .filter_map(|op| coins.get(op)?.spend.map(|(txid, _)| (*op, txid)))
            .collect()
    }

    fn spent_coins(
        &self,
        outpoints: &[(OutPoint, Txid)],
    ) -> (Vec<(OutPoint, Txid, i32, u32)>, Vec<OutPoint>) {
        let ops: Vec<OutPoint> = outpoints.iter().map(|(op, _)| *op).collect();
        let coins = self.lock().coins(Some(&ops));
        let mut spent = Vec::new();
        let mut expired_spending = Vec::new();
        for (op, spend_txid) in outpoints {
            if let Some(c) = coins.get(op) {
                match c.spend {
                    Some((txid, block)) if txid == *spend_txid => {
                        if let Some(b) = block {
                            spent.push((*op, txid, b.height, b.time));
                        }
                    }
                    _ => expired_spending.push(*op),
                }
            }
        }
        (spent, expired_spending)
    }

    fn common_ancestor(&self, tip: &BlockChainTip) -> Option<BlockChainTip> {
        // Called when a former tip of ours isn't in our local chain anymore: the reorganization
        // was already handled when scanning, so the highest block we have below it is common.
        let inner = self.lock();
        inner
            .state
            .chain
            .range(..tip.height)
            .next_back()
            .map(|(height, hash)| BlockChainTip {
                height: *height,
                hash: *hash,
            })
    }

    fn broadcast_tx(&self, tx: &Transaction) -> Result<(), String> {
        self.lock().broadcast(tx)
    }

    fn start_rescan(&mut self, _desc: &LianaDescriptor, timestamp: u32) -> Result<(), String> {
        let mut inner = self.lock();
        let start = inner
            .block_before_date(timestamp)
            .map_err(|e| e.to_string())?;
        let end_height = inner.tip().height;
        log::info!("Rescanning from height {} to {}", start.height, end_height);
        inner.state.chain.insert(start.height, start.hash);
        inner.state.rescan = Some(Rescan {
            start,
            cursor: start,
            end_height,
        });
        inner.dirty = true;
        inner.save();
        Ok(())
    }

    fn rescan_progress(&self) -> Option<f64> {
        let inner = self.lock();
        inner.state.rescan.as_ref().map(|r| {
            let total = (r.end_height - r.start.height).max(1) as f64;
            ((r.cursor.height - r.start.height) as f64 / total).min(0.9999)
        })
    }

    fn block_before_date(&self, timestamp: u32) -> Option<BlockChainTip> {
        let inner = self.lock();
        match inner.block_before_date(timestamp) {
            Ok(b) => Some(b.into()),
            Err(e) => {
                log::error!("Finding the block before {timestamp}: {e}");
                None
            }
        }
    }

    fn wallet_transaction(&self, txid: &Txid) -> Option<(Transaction, Option<Block>)> {
        self.lock()
            .state
            .txs
            .get(txid)
            .map(|t| (t.tx.clone(), t.block.map(Block::from)))
    }

    fn mempool_spenders(&self, _outpoints: &[OutPoint]) -> Vec<MempoolEntry> {
        Vec::new()
    }

    fn mempool_entry(&self, _txid: &Txid) -> Option<MempoolEntry> {
        None
    }
}
