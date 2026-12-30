//! Stand-in for `tokio::runtime::Handle`. A browser tab cannot block, so `block_on` only works for
//! futures that complete without waiting; others must become `Task`s.

pub use upstream::runtime::*;

#[derive(Debug, Clone, Copy)]
pub struct Handle;

impl Handle {
    pub fn current() -> Self {
        Handle
    }

    pub fn block_on<F: std::future::Future>(&self, future: F) -> F::Output {
        use std::task::{Context, Poll};
        let mut future = std::pin::pin!(future);
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        for _ in 0..1000 {
            if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
                return out;
            }
        }
        panic!("block_on: future did not complete synchronously in the browser");
    }
}
