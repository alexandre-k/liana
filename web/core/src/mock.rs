//! An in-memory Bitcoin backend, holding a fixed chain state. Used to exercise the upstream
//! daemon logic in a WebAssembly runtime before the compact block filters backend exists.

use std::collections::HashMap;

use liana::descriptors;
use lianad::embed::{
    BitcoinInterface, Block, BlockChainTip, MempoolEntry, SyncProgress, UTxO, UTxOAddress,
};
use lianad::miniscript::bitcoin::{self, bip32::ChildNumber, hashes::Hash};

/// A chain with a fixed tip and a set of confirmed wallet transactions.
pub struct MockChain {
    pub tip: BlockChainTip,
    pub tip_time: u32,
    /// Wallet transactions, with the block they were confirmed in.
    pub txs: HashMap<bitcoin::Txid, (bitcoin::Transaction, Block)>,
    /// Coins paying to the wallet: outpoint, amount, derivation index and whether change.
    pub coins: Vec<(bitcoin::OutPoint, bitcoin::Amount, ChildNumber, bool)>,
    /// Transactions handed to `broadcast_tx`.
    pub broadcast: std::sync::Arc<std::sync::Mutex<Vec<bitcoin::Transaction>>>,
}

fn block_hash(height: i32) -> bitcoin::BlockHash {
    let mut bytes = [0u8; 32];
    bytes[..4].copy_from_slice(&height.to_be_bytes());
    bitcoin::BlockHash::from_byte_array(bytes)
}

impl MockChain {
    pub fn new(tip_height: i32, tip_time: u32) -> Self {
        MockChain {
            tip: BlockChainTip {
                hash: block_hash(tip_height),
                height: tip_height,
            },
            tip_time,
            txs: HashMap::new(),
            coins: Vec::new(),
            broadcast: Default::default(),
        }
    }

    /// Add a confirmed transaction paying `amount` to the given wallet address.
    pub fn fund(
        &mut self,
        address: &bitcoin::Address,
        amount: bitcoin::Amount,
        derivation_index: ChildNumber,
        is_change: bool,
        height: i32,
        time: u32,
    ) -> bitcoin::OutPoint {
        let tx = bitcoin::Transaction {
            version: bitcoin::transaction::Version::TWO,
            lock_time: bitcoin::absolute::LockTime::ZERO,
            input: vec![bitcoin::TxIn {
                previous_output: bitcoin::OutPoint::new(
                    bitcoin::Txid::from_byte_array([self.txs.len() as u8 + 1; 32]),
                    0,
                ),
                ..Default::default()
            }],
            output: vec![bitcoin::TxOut {
                value: amount,
                script_pubkey: address.script_pubkey(),
            }],
        };
        let outpoint = bitcoin::OutPoint::new(tx.compute_txid(), 0);
        let block = Block {
            hash: block_hash(height),
            height,
            time,
        };
        self.txs.insert(outpoint.txid, (tx, block));
        self.coins
            .push((outpoint, amount, derivation_index, is_change));
        outpoint
    }

    fn coin_height(&self, op: &bitcoin::OutPoint) -> Option<&Block> {
        self.txs.get(&op.txid).map(|(_, b)| b)
    }
}

impl BitcoinInterface for MockChain {
    fn genesis_block_timestamp(&self) -> u32 {
        1_598_918_400
    }

    fn genesis_block(&self) -> BlockChainTip {
        BlockChainTip {
            hash: block_hash(0),
            height: 0,
        }
    }

    fn sync_progress(&self) -> SyncProgress {
        let h = self.tip.height as u64;
        SyncProgress::new(1.0, h, h)
    }

    fn chain_tip(&self) -> BlockChainTip {
        self.tip
    }

    fn tip_time(&self) -> Option<u32> {
        Some(self.tip_time)
    }

    fn is_in_chain(&self, tip: &BlockChainTip) -> bool {
        tip.height <= self.tip.height && tip.hash == block_hash(tip.height)
    }

    fn sync_wallet(
        &mut self,
        _receive_index: ChildNumber,
        _change_index: ChildNumber,
    ) -> Result<Option<BlockChainTip>, String> {
        Ok(None)
    }

    fn received_coins(
        &self,
        tip: &BlockChainTip,
        _descs: &[descriptors::SinglePathLianaDesc],
    ) -> Vec<UTxO> {
        self.coins
            .iter()
            .filter_map(|(op, amount, index, is_change)| {
                let block = self.coin_height(op)?;
                if block.height <= tip.height {
                    return None;
                }
                Some(UTxO {
                    outpoint: *op,
                    amount: *amount,
                    block_height: Some(block.height),
                    address: UTxOAddress::DerivIndex(*index, *is_change),
                    is_immature: false,
                })
            })
            .collect()
    }

    fn confirmed_coins(
        &self,
        outpoints: &[bitcoin::OutPoint],
    ) -> (Vec<(bitcoin::OutPoint, i32, u32)>, Vec<bitcoin::OutPoint>) {
        let confirmed = outpoints
            .iter()
            .filter_map(|op| self.coin_height(op).map(|b| (*op, b.height, b.time)))
            .collect();
        (confirmed, Vec::new())
    }

    fn spending_coins(
        &self,
        _outpoints: &[bitcoin::OutPoint],
    ) -> Vec<(bitcoin::OutPoint, bitcoin::Txid)> {
        Vec::new()
    }

    fn spent_coins(
        &self,
        _outpoints: &[(bitcoin::OutPoint, bitcoin::Txid)],
    ) -> (
        Vec<(bitcoin::OutPoint, bitcoin::Txid, i32, u32)>,
        Vec<bitcoin::OutPoint>,
    ) {
        (Vec::new(), Vec::new())
    }

    fn common_ancestor(&self, _tip: &BlockChainTip) -> Option<BlockChainTip> {
        None
    }

    fn broadcast_tx(&self, tx: &bitcoin::Transaction) -> Result<(), String> {
        self.broadcast.lock().unwrap().push(tx.clone());
        Ok(())
    }

    fn start_rescan(
        &mut self,
        _desc: &descriptors::LianaDescriptor,
        _timestamp: u32,
    ) -> Result<(), String> {
        Ok(())
    }

    fn rescan_progress(&self) -> Option<f64> {
        None
    }

    fn block_before_date(&self, _timestamp: u32) -> Option<BlockChainTip> {
        Some(self.genesis_block())
    }

    fn wallet_transaction(
        &self,
        txid: &bitcoin::Txid,
    ) -> Option<(bitcoin::Transaction, Option<Block>)> {
        self.txs.get(txid).map(|(tx, b)| (tx.clone(), Some(*b)))
    }

    fn mempool_spenders(&self, _outpoints: &[bitcoin::OutPoint]) -> Vec<MempoolEntry> {
        Vec::new()
    }

    fn mempool_entry(&self, _txid: &bitcoin::Txid) -> Option<MempoolEntry> {
        None
    }
}
