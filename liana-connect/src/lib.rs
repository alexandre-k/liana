//! Liana Connect
//!
//! This crate provides shared protocol types and domain models for
//! Liana Connect client/server communication.

pub mod keys;
pub mod wallets;
pub mod ws_business;
pub use tungstenite;

// Browser build: futures there are not Send (web/platform/async-trait).
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
extern crate liana_web_async_trait as async_trait;
