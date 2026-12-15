//! HTTP requests to the user's own Bitcoin node, made by the host (the Web Worker).
//!
//! The daemon is synchronous, so requests are too: the worker answers them with a synchronous
//! `XMLHttpRequest`, which browsers allow in workers. Paths are relative to the node's base URL,
//! which the worker sets (`<app>/node/`).

/// A synchronous HTTP client.
pub trait Http: Send {
    /// Make a request and return the status code and the body. An `Err` means no answer was
    /// received at all (network error).
    fn request(&self, method: &str, path: &str, body: &[u8]) -> Result<(u16, Vec<u8>), String>;

    /// Ask the host to fetch these `GET` paths in parallel, ahead of the synchronous requests
    /// for them. Returns whether it started fetching: the caller should then give the host back
    /// control (return from the current call), so that the fetches complete, before it makes
    /// those requests. The default (no host) fetches nothing.
    fn prefetch(&self, _paths: &[String]) -> bool {
        false
    }
}

/// The host's HTTP client: the `liana_host.http` import of the WebAssembly module.
pub struct HostHttp;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "liana_host")]
extern "C" {
    /// Make the request described by the JSON object at `req_ptr` (`{"method", "path", "body"}`,
    /// with the body hex-encoded). Returns the address (high 32 bits) and length (low 32 bits) of
    /// an answer allocated with `liana_alloc`: the status code as a little-endian `u16`, then the
    /// body. A status of 0 means a network error, described in the body.
    fn http(req_ptr: *const u8, req_len: usize) -> u64;
    /// Start fetching the `GET` paths of the JSON array at `req_ptr`, in parallel, once the
    /// module returns. Their answers are then served to [`http`] without a new request. Returns
    /// how many it will fetch.
    fn prefetch(req_ptr: *const u8, req_len: usize) -> u32;
}

impl Http for HostHttp {
    #[cfg(target_arch = "wasm32")]
    fn request(&self, method: &str, path: &str, body: &[u8]) -> Result<(u16, Vec<u8>), String> {
        use lianad::miniscript::bitcoin::hex::DisplayHex;
        let req = serde_json::json!({
            "method": method,
            "path": path,
            "body": body.to_lower_hex_string(),
        })
        .to_string();
        let packed = unsafe { http(req.as_ptr(), req.len()) };
        let (ptr, len) = (
            (packed >> 32) as usize as *mut u8,
            (packed & 0xffff_ffff) as usize,
        );
        if ptr.is_null() || len < 2 {
            return Err("Invalid answer from the host".to_string());
        }
        let answer = unsafe { Vec::from_raw_parts(ptr, len, len) };
        let status = u16::from_le_bytes([answer[0], answer[1]]);
        let body = answer[2..].to_vec();
        if status == 0 {
            return Err(String::from_utf8_lossy(&body).into_owned());
        }
        Ok((status, body))
    }

    #[cfg(target_arch = "wasm32")]
    fn prefetch(&self, paths: &[String]) -> bool {
        let req = serde_json::to_string(paths).expect("Strings always serialize");
        unsafe { prefetch(req.as_ptr(), req.len()) > 0 }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn request(&self, _: &str, _: &str, _: &[u8]) -> Result<(u16, Vec<u8>), String> {
        Err("No HTTP client outside of the browser".to_string())
    }
}
