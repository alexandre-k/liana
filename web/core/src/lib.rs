//! Liana wallet logic for the browser.
//!
//! Everything that builds, checks or broadcasts transactions comes unchanged from the upstream
//! `liana` and `lianad` crates. This crate only provides what a browser needs around them:
//! a Bitcoin backend reading compact block filters from the user's node (see [`cbf`]) and helpers to start the daemon.

pub mod backend;
pub mod backup;
pub mod cbf;
pub mod http;
pub mod mock;
pub mod reactor;
pub mod testnode;

pub use lianad::embed::EmbeddedDaemon;
pub use lianad::{commands, config, miniscript};
