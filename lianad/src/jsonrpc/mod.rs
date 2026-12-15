// Also built with the "embed" feature, for embedders that serve the JSON-RPC API themselves.
#[cfg(any(unix, feature = "embed"))]
pub(crate) mod api;
#[cfg(any(unix, feature = "embed"))]
pub mod rpc;
pub mod server;
