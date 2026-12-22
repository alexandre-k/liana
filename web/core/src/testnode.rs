//! A fake Bitcoin node for tests: a chain of blocks built on the fly, served through the same
//! REST endpoints and encodings as Bitcoin Core (plus the `broadcast` proxy endpoint).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use lianad::miniscript::bitcoin::{
    self, absolute, bip158::BlockFilter, block, consensus, hashes::Hash, transaction, Amount,
    BlockHash, CompactTarget, Network, OutPoint, ScriptBuf, Sequence, Transaction, TxIn,
    TxMerkleNode, TxOut, Txid, Witness,
};

use crate::http::Http;

pub struct TestChain {
    pub network: Network,
    pub blocks: Vec<bitcoin::Block>,
    pub mempool: HashMap<Txid, Transaction>,
    /// Every output ever created, for the filters' input scripts.
    outputs: HashMap<OutPoint, TxOut>,
    /// Transactions broadcast through the `broadcast` endpoint.
    pub broadcast: Vec<Transaction>,
    /// Requests served, by kind, for tests on the number of requests.
    pub requests: HashMap<String, usize>,
    /// When set, every request fails as if the node were unreachable.
    pub offline: bool,
}

/// A shareable test node, usable as the backend's HTTP client.
#[derive(Clone)]
pub struct TestNode(pub Arc<Mutex<TestChain>>);

impl TestNode {
    pub fn new(network: Network) -> Self {
        let genesis = bitcoin::constants::genesis_block(network);
        TestNode(Arc::new(Mutex::new(TestChain {
            network,
            blocks: vec![genesis],
            mempool: HashMap::new(),
            outputs: HashMap::new(),
            broadcast: Vec::new(),
            requests: HashMap::new(),
            offline: false,
        })))
    }

    pub fn chain(&self) -> std::sync::MutexGuard<'_, TestChain> {
        self.0.lock().unwrap()
    }
}

impl TestChain {
    pub fn height(&self) -> i32 {
        self.blocks.len() as i32 - 1
    }

    pub fn tip_hash(&self) -> BlockHash {
        self.blocks.last().unwrap().block_hash()
    }

    /// Mine a block with these transactions, plus the mempool's if `with_mempool`.
    pub fn mine(&mut self, mut txs: Vec<Transaction>, with_mempool: bool) -> BlockHash {
        let height = self.blocks.len() as i64;
        let prev = self.blocks.last().unwrap().header;
        if with_mempool {
            txs.extend(self.mempool.drain().map(|(_, tx)| tx));
        }
        let ids: Vec<Txid> = txs.iter().map(|t| t.compute_txid()).collect();
        self.mempool.retain(|id, _| !ids.contains(id));
        let coinbase = Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint::null(),
                script_sig: bitcoin::script::Builder::new()
                    .push_int(height)
                    .push_int(0)
                    .into_script(),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            }],
            output: vec![TxOut {
                value: Amount::from_sat(50_0000_0000),
                script_pubkey: ScriptBuf::new_op_return([height as u8]),
            }],
        };
        let mut txdata = vec![coinbase];
        txdata.extend(txs);
        let mut block = bitcoin::Block {
            header: block::Header {
                version: block::Version::TWO,
                prev_blockhash: prev.block_hash(),
                merkle_root: TxMerkleNode::all_zeros(),
                time: prev.time + 600,
                bits: CompactTarget::from_consensus(0x207fffff),
                nonce: height as u32,
            },
            txdata,
        };
        block.header.merkle_root = block.compute_merkle_root().unwrap();
        for tx in &block.txdata {
            let txid = tx.compute_txid();
            for (vout, out) in tx.output.iter().enumerate() {
                self.outputs
                    .insert(OutPoint::new(txid, vout as u32), out.clone());
            }
        }
        let hash = block.block_hash();
        self.blocks.push(block);
        hash
    }

    /// Mine `n` empty blocks.
    pub fn mine_empty(&mut self, n: usize) {
        for _ in 0..n {
            self.mine(Vec::new(), false);
        }
    }

    /// Remove the last `depth` blocks, putting their transactions back in the mempool.
    pub fn disconnect(&mut self, depth: usize) {
        for _ in 0..depth {
            let block = self.blocks.pop().unwrap();
            for tx in block.txdata.into_iter().skip(1) {
                self.mempool.insert(tx.compute_txid(), tx);
            }
        }
    }

    /// A transaction paying `amount` to `spk`, from an output nobody else uses.
    pub fn payment(&self, spk: ScriptBuf, amount: Amount) -> Transaction {
        let seed = self.outputs.len() as u64 + self.mempool.len() as u64 + self.blocks.len() as u64;
        let mut bytes = [0u8; 32];
        bytes[..8].copy_from_slice(&seed.to_le_bytes());
        bytes[31] = 0xfe;
        Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint::new(Txid::from_byte_array(bytes), 0),
                ..Default::default()
            }],
            output: vec![TxOut {
                value: amount,
                script_pubkey: spk,
            }],
        }
    }

    fn filter(&self, block: &bitcoin::Block) -> Vec<u8> {
        let filter = BlockFilter::new_script_filter(block, |op| {
            Ok(self
                .outputs
                .get(op)
                .map(|o| o.script_pubkey.clone())
                .unwrap_or_default())
        })
        .unwrap();
        let mut out = vec![0u8];
        out.extend(consensus::serialize(&block.block_hash()));
        out.extend(consensus::serialize(&filter.content));
        out
    }

    fn find(&self, hash: &BlockHash) -> Option<usize> {
        self.blocks.iter().position(|b| b.block_hash() == *hash)
    }

    /// Answer a request like Bitcoin Core's REST interface does.
    pub fn handle(&mut self, method: &str, path: &str, body: &[u8]) -> (u16, Vec<u8>) {
        let path = path.trim_start_matches('/');
        let kind = path
            .split(['/', '.', '?'])
            .take(2)
            .collect::<Vec<_>>()
            .join("/");
        *self.requests.entry(kind).or_default() += 1;
        let not_found = (404, b"not found".to_vec());
        if method == "POST" && path == "broadcast" {
            let hex = String::from_utf8_lossy(body);
            return match consensus::encode::deserialize_hex::<Transaction>(hex.trim()) {
                Ok(tx) => {
                    let txid = tx.compute_txid();
                    self.broadcast.push(tx.clone());
                    self.mempool.insert(txid, tx);
                    (200, txid.to_string().into_bytes())
                }
                Err(e) => (400, e.to_string().into_bytes()),
            };
        }
        let (route, query) = path.split_once('?').unwrap_or((path, ""));
        let parts: Vec<&str> = route.split('/').collect();
        match parts.as_slice() {
            ["rest", "chaininfo.json"] => {
                let json = serde_json::json!({
                    "chain": self.network.to_core_arg(),
                    "blocks": self.height(),
                    "headers": self.height(),
                    "bestblockhash": self.tip_hash().to_string(),
                });
                (200, json.to_string().into_bytes())
            }
            ["rest", "blockhashbyheight", h] => {
                let h: usize = h.trim_end_matches(".bin").parse().unwrap();
                match self.blocks.get(h) {
                    Some(b) => (200, consensus::serialize(&b.block_hash())),
                    None => not_found,
                }
            }
            ["rest", "headers", h] => {
                let hash: BlockHash = h.trim_end_matches(".bin").parse().unwrap();
                let count: usize = query
                    .strip_prefix("count=")
                    .map(|c| c.parse().unwrap())
                    .unwrap_or(5);
                let mut out = Vec::new();
                if let Some(start) = self.find(&hash) {
                    for b in self.blocks.iter().skip(start).take(count) {
                        out.extend(consensus::serialize(&b.header));
                    }
                }
                (200, out)
            }
            ["rest", "blockfilter", "basic", h] => {
                let hash: BlockHash = h.trim_end_matches(".bin").parse().unwrap();
                match self.find(&hash) {
                    Some(i) => (200, self.filter(&self.blocks[i])),
                    None => not_found,
                }
            }
            ["rest", "block", h] => {
                let hash: BlockHash = h.trim_end_matches(".bin").parse().unwrap();
                match self.find(&hash) {
                    Some(i) => (200, consensus::serialize(&self.blocks[i])),
                    None => not_found,
                }
            }
            ["rest", "tx", t] => {
                let txid: Txid = t.trim_end_matches(".bin").parse().unwrap();
                match self.mempool.get(&txid) {
                    Some(tx) => (200, consensus::serialize(tx)),
                    None => not_found,
                }
            }
            _ => (400, format!("Unknown path {path}").into_bytes()),
        }
    }
}

impl Http for TestNode {
    fn request(&self, method: &str, path: &str, body: &[u8]) -> Result<(u16, Vec<u8>), String> {
        let mut chain = self.chain();
        if chain.offline {
            return Err("Network error".to_string());
        }
        Ok(chain.handle(method, path, body))
    }
}
