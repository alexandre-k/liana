//! The compact block filters backend driving the upstream daemon, against a fake node serving
//! Bitcoin Core's REST encodings.

use std::{
    collections::HashMap,
    path::PathBuf,
    str::FromStr,
    sync::{Arc, Mutex},
    time::Duration,
};

use liana::descriptors::LianaDescriptor;
use liana_web_core::{cbf::CompactFilters, http::Http, testnode::TestNode, EmbeddedDaemon};
use lianad::{
    config::{BitcoinConfig, Config},
    datadir::DataDirectory,
    embed::BitcoinInterface,
    miniscript::bitcoin::{
        absolute, bip32::ChildNumber, secp256k1, transaction, Amount, Network, OutPoint, ScriptBuf,
        Transaction, TxIn, TxOut,
    },
};

const DESC: &str = "wsh(or_d(pk([f5acc2fd]tpubD6NzVbkrYhZ4YgUx2ZLNt2rLYAMTdYysCRzKoLu2BeSHKvzqPaBDvf17GeBPnExUVPkuBpx4kniP964e2MxyzzazcXLptxLXModSVCVEV1T/<0;1>/*),and_v(v:pkh([8a64f2a9]tpubD6NzVbkrYhZ4WmzFjvQrp7sDa4ECUxTi9oby8K4FZkd3XCBtEdKwUiQyYJaxiJo5y42gyDWEczrFpozEjeLxMPxjf2WtkfcbpUdfvNnozWF/<0;1>/*),older(10))))#d72le4dr";
const NETWORK: Network = Network::Regtest;

struct Setup {
    node: TestNode,
    datadir: PathBuf,
    desc: LianaDescriptor,
}

impl Setup {
    fn new(name: &str) -> Self {
        let datadir =
            std::env::temp_dir().join(format!("liana-web-cbf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&datadir);
        Setup {
            node: TestNode::new(NETWORK),
            datadir,
            desc: LianaDescriptor::from_str(DESC).unwrap(),
        }
    }

    fn spk(&self, index: u32, change: bool) -> ScriptBuf {
        let secp = secp256k1::Secp256k1::verification_only();
        let desc = if change {
            self.desc.change_descriptor()
        } else {
            self.desc.receive_descriptor()
        };
        desc.derive(ChildNumber::from_normal_idx(index).unwrap(), &secp)
            .script_pubkey()
    }

    fn start(&self) -> (EmbeddedDaemon, liana_web_core::cbf::Handle) {
        self.start_with(Box::new(self.node.clone()))
    }

    fn start_with(&self, http: Box<dyn Http>) -> (EmbeddedDaemon, liana_web_core::cbf::Handle) {
        let config = Config::new(
            BitcoinConfig {
                network: NETWORK,
                poll_interval_secs: Duration::from_secs(30),
            },
            None,
            log::LevelFilter::Info,
            self.desc.clone(),
            DataDirectory::new(self.datadir.clone()),
        );
        let backend = CompactFilters::new(
            http,
            NETWORK,
            &self.desc,
            Some(self.datadir.join("compact_filters.json")),
        );
        let handle = backend.handle();
        let daemon = EmbeddedDaemon::start(config, backend).expect("daemon starts");
        (daemon, handle)
    }
}

/// Scan until done, then let the daemon poll. Returns the number of steps.
fn sync(daemon: &mut EmbeddedDaemon, handle: &liana_web_core::cbf::Handle) -> usize {
    let mut steps = 1;
    while handle.step(Duration::from_secs(5)).expect("step") {
        steps += 1;
        assert!(steps < 1000);
    }
    assert!(daemon.poll(), "synced");
    steps
}

fn coins(daemon: &EmbeddedDaemon) -> Vec<lianad::commands::ListCoinsEntry> {
    daemon.control().list_coins(&[], &[]).coins
}

/// A transaction spending `outpoint` to an external script, with change to our change index 0.
fn spend(setup: &Setup, outpoint: OutPoint, amount: Amount) -> Transaction {
    Transaction {
        version: transaction::Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: outpoint,
            ..Default::default()
        }],
        output: vec![
            TxOut {
                value: Amount::from_sat(10_000),
                script_pubkey: ScriptBuf::new_op_return([1]),
            },
            TxOut {
                value: amount - Amount::from_sat(11_000),
                script_pubkey: setup.spk(0, true),
            },
        ],
    }
}

#[test]
fn receive_spend_reorg_restart() {
    let setup = Setup::new("main");
    setup.node.chain().mine_empty(100);

    let (mut daemon, handle) = setup.start();
    sync(&mut daemon, &handle);
    assert_eq!(daemon.control().get_info().block_height, 100);
    assert!(coins(&daemon).is_empty());

    // A payment to receive address 0, then one far past it (within the lookahead).
    let pay0 = {
        let mut chain = setup.node.chain();
        let tx = chain.payment(setup.spk(0, false), Amount::from_sat(100_000));
        chain.mine(vec![tx.clone()], false);
        chain.mine_empty(2);
        tx
    };
    let pay150 = {
        let mut chain = setup.node.chain();
        let tx = chain.payment(setup.spk(150, false), Amount::from_sat(50_000));
        chain.mine(vec![tx.clone()], false);
        tx
    };
    sync(&mut daemon, &handle);
    let info = daemon.control().get_info();
    assert_eq!(info.block_height, 104);
    assert_eq!(
        info.receive_index, 150,
        "the receive index moves to the used one"
    );
    let c = coins(&daemon);
    assert_eq!(c.len(), 2);
    let coin0 = c
        .iter()
        .find(|c| c.outpoint.txid == pay0.compute_txid())
        .unwrap();
    assert_eq!(coin0.block_height, Some(101));
    assert_eq!(coin0.amount, Amount::from_sat(100_000));
    assert!(c.iter().any(|c| c.outpoint.txid == pay150.compute_txid()));

    // Spending coin 0, as `broadcastspend` does once the transaction is signed.
    let spend_tx = spend(&setup, coin0.outpoint, coin0.amount);
    let spend_txid = spend_tx.compute_txid();
    handle.broadcast_tx(&spend_tx).unwrap();
    sync(&mut daemon, &handle);
    let c = coins(&daemon);
    let spent = c.iter().find(|c| c.outpoint == coin0.outpoint).unwrap();
    assert_eq!(spent.spend_info.as_ref().unwrap().txid, spend_txid);
    assert_eq!(spent.spend_info.as_ref().unwrap().height, None);
    let change = c
        .iter()
        .find(|c| c.outpoint.txid == spend_txid)
        .expect("unconfirmed change");
    assert!(change.is_change && change.block_height.is_none() && change.is_from_self);

    // Mined: the spend and the change are confirmed.
    setup.node.chain().mine(Vec::new(), true);
    sync(&mut daemon, &handle);
    let c = coins(&daemon);
    let spent = c.iter().find(|c| c.outpoint == coin0.outpoint).unwrap();
    assert_eq!(spent.spend_info.as_ref().unwrap().height, Some(105));
    let change = c.iter().find(|c| c.outpoint.txid == spend_txid).unwrap();
    assert_eq!(change.block_height, Some(105));

    // A reorganization: the last 3 blocks are replaced by 4 others, the spend confirmed in the
    // second of them.
    {
        let mut chain = setup.node.chain();
        chain.disconnect(3);
        chain.mine_empty(1);
        chain.mine(Vec::new(), true);
        chain.mine_empty(2);
        assert_eq!(chain.height(), 106);
    }
    sync(&mut daemon, &handle);
    assert_eq!(daemon.control().get_info().block_height, 106);
    let c = coins(&daemon);
    let spent = c.iter().find(|c| c.outpoint == coin0.outpoint).unwrap();
    assert_eq!(spent.spend_info.as_ref().unwrap().height, Some(104));
    let change = c.iter().find(|c| c.outpoint.txid == spend_txid).unwrap();
    assert_eq!(change.block_height, Some(104));
    assert!(c.iter().any(|c| c.outpoint.txid == pay150.compute_txid()));
    assert_eq!(c.len(), 3);

    // The node is unreachable: the wallet still answers, with what it knows.
    setup.node.chain().offline = true;
    assert!(handle.step(Duration::from_secs(1)).is_err());
    assert!(daemon.poll());
    assert_eq!(coins(&daemon).len(), 3);
    setup.node.chain().offline = false;

    // Restart: the backend's state is read back and nothing is scanned again.
    drop(daemon);
    setup.node.chain().mine_empty(1);
    setup.node.chain().requests.clear();
    let (mut daemon, handle) = setup.start();
    sync(&mut daemon, &handle);
    assert_eq!(daemon.control().get_info().block_height, 107);
    assert_eq!(coins(&daemon).len(), 3);
    let filters = setup
        .node
        .chain()
        .requests
        .get("rest/blockfilter")
        .copied()
        .unwrap_or(0);
    assert_eq!(filters, 1, "only the new block is scanned");
}

#[test]
fn replaced_and_dropped_transactions() {
    let setup = Setup::new("rbf");
    setup.node.chain().mine_empty(10);
    let (mut daemon, handle) = setup.start();
    sync(&mut daemon, &handle);
    let pay = {
        let mut chain = setup.node.chain();
        let tx = chain.payment(setup.spk(0, false), Amount::from_sat(100_000));
        chain.mine(vec![tx.clone()], false);
        tx
    };
    sync(&mut daemon, &handle);
    let outpoint = OutPoint::new(pay.compute_txid(), 0);

    // A spend, then a replacement with a higher fee.
    let first = spend(&setup, outpoint, Amount::from_sat(100_000));
    handle.broadcast_tx(&first).unwrap();
    sync(&mut daemon, &handle);
    let mut second = first.clone();
    second.output[1].value -= Amount::from_sat(1_000);
    setup.node.chain().mempool.remove(&first.compute_txid());
    handle.broadcast_tx(&second).unwrap();
    sync(&mut daemon, &handle);
    let c = coins(&daemon);
    let spent = c.iter().find(|c| c.outpoint == outpoint).unwrap();
    assert_eq!(
        spent.spend_info.as_ref().unwrap().txid,
        second.compute_txid()
    );
    assert!(!c.iter().any(|c| c.outpoint.txid == first.compute_txid()));
    assert!(c.iter().any(|c| c.outpoint.txid == second.compute_txid()));

    // The replacement leaves the mempool without being mined: the coin is unspent again.
    setup.node.chain().mempool.clear();
    sync(&mut daemon, &handle);
    let c = coins(&daemon);
    let coin = c.iter().find(|c| c.outpoint == outpoint).unwrap();
    assert!(coin.spend_info.is_none());
    assert_eq!(c.len(), 1);
}

#[test]
fn rescan_finds_older_coins() {
    let setup = Setup::new("rescan");
    let (old_pay, old_time) = {
        let mut chain = setup.node.chain();
        chain.mine_empty(20);
        let tx = chain.payment(setup.spk(3, false), Amount::from_sat(70_000));
        chain.mine(vec![tx.clone()], false);
        let change = chain.payment(setup.spk(2, true), Amount::from_sat(5_000));
        chain.mine(vec![change], false);
        chain.mine_empty(20);
        (tx, chain.blocks[15].header.time)
    };
    let (mut daemon, handle) = setup.start();
    sync(&mut daemon, &handle);
    assert!(coins(&daemon).is_empty(), "a new wallet starts at the tip");

    daemon.control_mut().start_rescan(old_time).unwrap();
    assert!(daemon.control().get_info().rescan_progress.is_some());
    sync(&mut daemon, &handle);
    // The poll after the rescan is done rolls the wallet back and picks up the coins.
    daemon.poll();
    let info = daemon.control().get_info();
    assert_eq!(info.rescan_progress, None);
    assert_eq!(info.block_height, 42);
    let c = coins(&daemon);
    assert_eq!(c.len(), 2);
    let coin = c
        .iter()
        .find(|c| c.outpoint.txid == old_pay.compute_txid())
        .unwrap();
    assert_eq!(coin.block_height, Some(21));
    assert_eq!(info.receive_index, 3);
    assert_eq!(info.change_index, 2);
}

#[test]
fn wrong_network_is_an_error() {
    let setup = Setup::new("net");
    let backend = CompactFilters::new(
        Box::new(TestNode::new(Network::Signet)),
        NETWORK,
        &setup.desc,
        None,
    );
    let err = backend.handle().step(Duration::from_secs(1)).unwrap_err();
    assert!(err.contains("signet"), "{err}");
    assert!(!backend.sync_progress().is_complete());
}

/// A host that fetches ahead, like the Web Worker: prefetched answers are kept until asked for.
#[derive(Clone, Default)]
struct Prefetched {
    cache: Arc<Mutex<HashMap<String, (u16, Vec<u8>)>>>,
    /// Paths of each prefetch, and requests the cache answered.
    batches: Arc<Mutex<Vec<Vec<String>>>>,
    hits: Arc<Mutex<usize>>,
}

struct PrefetchingNode(TestNode, Prefetched);

impl Http for PrefetchingNode {
    fn request(&self, method: &str, path: &str, body: &[u8]) -> Result<(u16, Vec<u8>), String> {
        if let Some(answer) = self.1.cache.lock().unwrap().remove(path) {
            *self.1.hits.lock().unwrap() += 1;
            return Ok(answer);
        }
        self.0.request(method, path, body)
    }

    fn prefetch(&self, paths: &[String]) -> bool {
        let mut cache = self.1.cache.lock().unwrap();
        for path in paths {
            cache.insert(path.clone(), self.0.chain().handle("GET", path, &[]));
        }
        self.1.batches.lock().unwrap().push(paths.to_vec());
        !paths.is_empty()
    }
}

#[test]
fn filters_are_prefetched_in_batches() {
    let setup = Setup::new("prefetch");
    let host = Prefetched::default();
    let (mut daemon, handle) =
        setup.start_with(Box::new(PrefetchingNode(setup.node.clone(), host.clone())));
    sync(&mut daemon, &handle);

    // Away for two days: 300 blocks, one paying us. Then a rescan of all of them.
    let pay = {
        let mut chain = setup.node.chain();
        chain.mine_empty(150);
        let tx = chain.payment(setup.spk(1, false), Amount::from_sat(40_000));
        chain.mine(vec![tx.clone()], false);
        chain.mine_empty(149);
        tx
    };
    setup.node.chain().requests.clear();
    let steps = sync(&mut daemon, &handle);
    let batches: Vec<usize> = host
        .batches
        .lock()
        .unwrap()
        .iter()
        .map(|b| b.len())
        .collect();
    assert_eq!(batches, vec![144, 144, 12]);
    // One step per batch, then one to finish.
    assert_eq!(steps, 4);
    assert_eq!(*host.hits.lock().unwrap(), 300);
    // Every filter came from a prefetch: none was asked for again one at a time.
    assert_eq!(setup.node.chain().requests["rest/blockfilter"], 300);
    let c = coins(&daemon);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].outpoint.txid, pay.compute_txid());

    let time = setup.node.chain().blocks[1].header.time;
    daemon.control_mut().start_rescan(time).unwrap();
    sync(&mut daemon, &handle);
    daemon.poll();
    assert_eq!(daemon.control().get_info().rescan_progress, None);
    assert_eq!(coins(&daemon).len(), 1);
    assert_eq!(*host.hits.lock().unwrap(), 600);
    assert!(host.cache.lock().unwrap().is_empty());
}
