//! A fake Bitcoin node over HTTP, to try the browser app without a real node. Serves the app's
//! files too, so that the node is at `node/` next to the app like in production.
//!
//! Usage: testnode_server <app directory> [port]
//!
//! - `/node/...`: the REST endpoints the app uses (see `src/cbf.rs`), on a fake signet chain.
//! - `POST /control/mine?n=<blocks>`: mine blocks, including the mempool.
//! - `POST /control/pay?address=<address>&sat=<amount>`: pay to an address, unconfirmed.
//! - anything else: a file of the app directory.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
    str::FromStr,
};

use liana_web_core::testnode::TestNode;
use lianad::miniscript::bitcoin::{Address, Amount, Network};

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("app directory"));
    let port: u16 = std::env::args()
        .nth(2)
        .map(|p| p.parse().unwrap())
        .unwrap_or(8767);
    let node = TestNode::new(Network::Signet);
    node.chain().mine_empty(200);
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
    eprintln!("Serving {} and a fake signet node on http://127.0.0.1:{port}", dir.display());
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let target = parts.next().unwrap_or("/").to_string();
        let mut content_length = 0;
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = header.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
        }
        let mut body = vec![0; content_length];
        let _ = reader.read_exact(&mut body);

        let (status, content_type, out) = if let Some(path) = target.strip_prefix("/node/") {
            let (status, out) = node.chain().handle(&method, path, &body);
            (status, "application/octet-stream", out)
        } else if let Some(cmd) = target.strip_prefix("/control/") {
            let (cmd, query) = cmd.split_once('?').unwrap_or((cmd, ""));
            let param = |name: &str| {
                query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix(&format!("{name}=")))
                    .map(str::to_string)
            };
            let mut chain = node.chain();
            match cmd {
                "mine" => {
                    let n: usize = param("n").and_then(|n| n.parse().ok()).unwrap_or(1);
                    for _ in 0..n {
                        chain.mine(Vec::new(), true);
                    }
                    (200, "text/plain", chain.height().to_string().into_bytes())
                }
                "pay" => {
                    let address = Address::from_str(&param("address").unwrap_or_default())
                        .map(|a| a.assume_checked());
                    let sat: u64 = param("sat").and_then(|s| s.parse().ok()).unwrap_or(100_000);
                    match address {
                        Ok(a) => {
                            let tx = chain.payment(a.script_pubkey(), Amount::from_sat(sat));
                            let txid = tx.compute_txid();
                            chain.mempool.insert(txid, tx);
                            (200, "text/plain", txid.to_string().into_bytes())
                        }
                        Err(e) => (400, "text/plain", e.to_string().into_bytes()),
                    }
                }
                _ => (404, "text/plain", b"unknown command".to_vec()),
            }
        } else {
            let path = target.split('?').next().unwrap_or("/");
            let path = if path == "/" { "/index.html" } else { path };
            let file = dir.join(path.trim_start_matches('/'));
            let content_type = match file.extension().and_then(|e| e.to_str()) {
                Some("html") => "text/html",
                Some("js") | Some("mjs") => "text/javascript",
                Some("wasm") => "application/wasm",
                Some("json") | Some("webmanifest") => "application/json",
                Some("png") => "image/png",
                Some("svg") => "image/svg+xml",
                _ => "application/octet-stream",
            };
            match std::fs::read(&file) {
                Ok(bytes) if !path.contains("..") => (200, content_type, bytes),
                _ => (404, "text/plain", b"not found".to_vec()),
            }
        };
        let head = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            out.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&out);
    }
}
