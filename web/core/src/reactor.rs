//! The daemon as a WebAssembly "reactor" module for a Web Worker (built for `wasm32-wasip1`).
//!
//! The worker script calls [`liana_call`] with a request and gets back a JSON answer:
//! `{"ok": <string>}` or `{"err": <string>}`. Requests:
//! - [`CALL_START`]: start the daemon; the body is the daemon configuration as TOML, as
//!   written by the GUI (`daemon.toml`).
//! - [`CALL_STOP`]: stop the daemon.
//! - [`CALL_RPC`]: a JSON-RPC request, answered by the daemon's own JSON-RPC handler.
//! - [`CALL_POLL`]: scan new blocks for a bounded time, then update the wallet like the daemon's
//!   poller does. Answers `{"more": bool, "error": string|null}` as a string: `more` asks to be
//!   called again right away, as there are more blocks to scan.

use std::{cell::RefCell, time::Duration};

use lianad::config::Config;
use lianad::embed::EmbeddedDaemon;

use crate::cbf;

pub const CALL_START: u32 = 0;
pub const CALL_STOP: u32 = 1;
pub const CALL_RPC: u32 = 2;
pub const CALL_POLL: u32 = 3;

/// How long a poll scans blocks before giving the worker back, so that it stays responsive.
const SCAN_BUDGET: Duration = Duration::from_millis(1500);

thread_local! {
    static DAEMON: RefCell<Option<(EmbeddedDaemon, cbf::Handle)>> = const { RefCell::new(None) };
    /// Why the last start failed, reported to the calls that follow.
    static START_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn start(body: &str) -> Result<String, String> {
    let res = try_start(body);
    START_ERROR.with(|e| *e.borrow_mut() = res.as_ref().err().cloned());
    res
}

fn try_start(body: &str) -> Result<String, String> {
    let config: Config =
        toml::from_str(body).map_err(|e| format!("Parsing daemon configuration: {e}"))?;
    config.check().map_err(|e| e.to_string())?;
    let (backend, handle) = crate::backend::from_config(&config)?;
    let daemon = EmbeddedDaemon::start(config, backend).map_err(|e| e.to_string())?;
    DAEMON.with(|d| *d.borrow_mut() = Some((daemon, handle)));
    Ok(String::new())
}

fn with_daemon<T>(f: impl FnOnce(&mut EmbeddedDaemon, &cbf::Handle) -> T) -> Result<T, String> {
    DAEMON.with(|d| {
        d.borrow_mut()
            .as_mut()
            .map(|(daemon, handle)| f(daemon, handle))
            .ok_or_else(|| {
                START_ERROR
                    .with(|e| e.borrow().clone())
                    .map(|e| format!("The daemon failed to start: {e}"))
                    .unwrap_or_else(|| "The daemon is not started".to_string())
            })
    })
}

/// Handle one request. Also usable natively, for tests.
pub fn call(kind: u32, body: &str) -> Result<String, String> {
    match kind {
        CALL_START => start(body),
        CALL_STOP => {
            DAEMON.with(|d| d.borrow_mut().take());
            Ok(String::new())
        }
        CALL_RPC => with_daemon(|d, _| d.handle_json_rpc(body)),
        CALL_POLL => with_daemon(poll),
        _ => Err(format!("Unknown call {kind}")),
    }
}

fn poll(daemon: &mut EmbeddedDaemon, handle: &cbf::Handle) -> String {
    let (more, error) = match handle.step(SCAN_BUDGET) {
        Ok(more) => (more, None),
        Err(e) => {
            log::warn!("Scanning the chain: {e}");
            (false, Some(e))
        }
    };
    // Also when the node can't be reached: the poller then works with what the backend knows.
    let synced = daemon.poll();
    serde_json::json!({ "more": more || (!synced && error.is_none()), "error": error }).to_string()
}

/// Allocate `len` bytes for the worker to write a request into.
#[no_mangle]
pub extern "C" fn liana_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Free memory returned by [`liana_alloc`] or [`liana_call`].
///
/// # Safety
/// `ptr` and `len` must come from one of these functions, and be freed only once.
#[no_mangle]
pub unsafe extern "C" fn liana_free(ptr: *mut u8, len: usize) {
    drop(Vec::from_raw_parts(ptr, 0, len));
}

/// Handle a request written at `ptr` (UTF-8, `len` bytes, allocated with [`liana_alloc`] and
/// freed here). Returns the answer's address in the high 32 bits and its length in the low 32
/// bits; free it with [`liana_free`].
///
/// # Safety
/// `ptr` and `len` must describe memory allocated with [`liana_alloc`].
#[no_mangle]
pub unsafe extern "C" fn liana_call(kind: u32, ptr: *mut u8, len: usize) -> u64 {
    let body = Vec::from_raw_parts(ptr, len, len);
    let answer = match std::str::from_utf8(&body) {
        Ok(body) => match std::panic::catch_unwind(|| call(kind, body)) {
            Ok(Ok(ok)) => serde_json::json!({ "ok": ok }),
            Ok(Err(err)) => serde_json::json!({ "err": err }),
            Err(_) => serde_json::json!({ "err": "The daemon panicked" }),
        },
        Err(e) => serde_json::json!({ "err": e.to_string() }),
    };
    let mut bytes = answer.to_string().into_bytes();
    bytes.shrink_to_fit();
    let (out_ptr, out_len) = (bytes.as_mut_ptr(), bytes.len());
    std::mem::forget(bytes);
    ((out_ptr as u64) << 32) | out_len as u64
}
