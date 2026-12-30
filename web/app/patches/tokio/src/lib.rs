//! See Cargo.toml.

pub use upstream::*;

pub mod fs;
pub mod runtime;
pub mod task;
pub mod time;

pub use task::spawn;

pub mod signal {
    /// Never resolves: a browser tab gets no Ctrl-C.
    pub async fn ctrl_c() -> std::io::Result<()> {
        std::future::pending().await
    }
}
