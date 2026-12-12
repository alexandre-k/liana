//! End-to-end check of the upstream wallet logic running in a WebAssembly (WASI) runtime:
//! start the daemon, sync a funded wallet, create a spend and a recovery transaction.
//!
//! Usage: smoke <data directory>

use std::{collections::HashMap, path::PathBuf, str::FromStr};

use liana::descriptors::LianaDescriptor;
use liana_web_core::{mock::MockChain, EmbeddedDaemon};
use lianad::{
    commands::{CoinStatus, CreateSpendResult},
    config::{BitcoinConfig, Config},
    datadir::DataDirectory,
    miniscript::bitcoin::{self, bip32::ChildNumber, secp256k1, Amount, Network},
};

// A Liana descriptor: a primary key, and a recovery key usable after 10 blocks.
const DESC: &str = "wsh(or_d(pk([f5acc2fd]tpubD6NzVbkrYhZ4YgUx2ZLNt2rLYAMTdYysCRzKoLu2BeSHKvzqPaBDvf17GeBPnExUVPkuBpx4kniP964e2MxyzzazcXLptxLXModSVCVEV1T/<0;1>/*),and_v(v:pkh([8a64f2a9]tpubD6NzVbkrYhZ4WmzFjvQrp7sDa4ECUxTi9oby8K4FZkd3XCBtEdKwUiQyYJaxiJo5y42gyDWEczrFpozEjeLxMPxjf2WtkfcbpUdfvNnozWF/<0;1>/*),older(10))))#d72le4dr";

fn main() {
    let datadir = PathBuf::from(std::env::args().nth(1).expect("data directory argument"));
    let network = Network::Signet;
    let secp = secp256k1::Secp256k1::verification_only();
    let desc = LianaDescriptor::from_str(DESC).expect("valid descriptor");

    // A chain at height 200 where receive address #0 got 100k sats at height 150.
    let mut chain = MockChain::new(200, 1_765_000_000);
    let addr0 = desc
        .receive_descriptor()
        .derive(0.into(), &secp)
        .address(network);
    let funded = chain.fund(
        &addr0,
        Amount::from_sat(100_000),
        ChildNumber::from_normal_idx(0).unwrap(),
        false,
        150,
        1_764_970_000,
    );
    let broadcast = chain.broadcast.clone();

    let config = Config::new(
        BitcoinConfig {
            network,
            poll_interval_secs: std::time::Duration::from_secs(30),
        },
        None,
        log::LevelFilter::Info,
        desc,
        DataDirectory::new(datadir),
    );
    let mut daemon = EmbeddedDaemon::start(config, chain).expect("daemon starts");
    assert!(daemon.poll(), "backend reports synced");

    let control = daemon.control();
    let info = control.get_info();
    println!("tip height: {}", info.block_height);

    let coins = control.list_coins(&[CoinStatus::Confirmed], &[]).coins;
    println!("confirmed coins: {}", coins.len());
    assert_eq!(coins.len(), 1);
    assert_eq!(coins[0].outpoint, funded);

    let next = control.get_new_address();
    println!(
        "new receive address: {} (index {})",
        next.address, next.derivation_index
    );

    // A spend through the primary path, with automatic coin selection.
    // An external address (pay-to-witness-script-hash of OP_TRUE).
    let dest = bitcoin::Address::p2wsh(&bitcoin::ScriptBuf::from(vec![0x51]), network)
        .as_unchecked()
        .clone();
    let mut destinations = HashMap::new();
    destinations.insert(dest.clone(), 30_000);
    match control
        .create_spend(&destinations, &[], 2, None)
        .expect("create_spend")
    {
        CreateSpendResult::Success { psbt, warnings } => {
            println!(
                "spend PSBT: {} inputs, {} outputs, fee {} sat, warnings {:?}",
                psbt.unsigned_tx.input.len(),
                psbt.unsigned_tx.output.len(),
                psbt.fee().unwrap().to_sat(),
                warnings
            );
            control.update_spend(psbt).expect("store spend");
        }
        CreateSpendResult::InsufficientFunds { missing } => {
            panic!("insufficient funds, missing {missing}")
        }
    }
    println!(
        "stored spends: {}",
        control.list_spend(None).unwrap().spend_txs.len()
    );

    // A recovery through the timelocked path: the coin has 51 confirmations, the timelock is 10.
    let recovery = control
        .create_recovery(dest, &[], 2, None)
        .expect("create_recovery");
    let seq = recovery.psbt.unsigned_tx.input[0].sequence;
    println!(
        "recovery PSBT: {} inputs, nSequence {}, warnings {:?}",
        recovery.psbt.unsigned_tx.input.len(),
        seq.0,
        recovery.warnings
    );
    assert_eq!(seq.0, 10);

    println!("broadcast so far: {}", broadcast.lock().unwrap().len());
    println!("OK");
}
