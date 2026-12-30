//! `tokio::task`, the part of it that Liana uses, on the browser's event loop.

pub use upstream::task::yield_now;

use futures_channel::oneshot;
use futures_util::future::{AbortHandle, Abortable};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

#[derive(Debug)]
pub struct JoinError(());

impl std::fmt::Display for JoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "task was cancelled")
    }
}
impl std::error::Error for JoinError {}

#[derive(Debug)]
pub struct JoinHandle<T> {
    abort: AbortHandle,
    finished: std::sync::Arc<std::sync::atomic::AtomicBool>,
    output: oneshot::Receiver<T>,
}

impl<T> JoinHandle<T> {
    pub fn abort(&self) {
        self.abort.abort();
    }
    pub fn is_finished(&self) -> bool {
        self.finished.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl<T> Future for JoinHandle<T> {
    type Output = Result<T, JoinError>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.output)
            .poll(cx)
            .map_err(|_| JoinError(()))
    }
}

pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + 'static,
    F::Output: 'static,
{
    let (abort, registration) = AbortHandle::new_pair();
    let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (sender, output) = oneshot::channel();
    let done = finished.clone();
    js_sys::futures::spawn_local(async move {
        if let Ok(value) = Abortable::new(future, registration).await {
            let _ = sender.send(value);
        }
        done.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    JoinHandle {
        abort,
        finished,
        output,
    }
}

/// Runs `f` on the browser's event loop: there is no other thread to block.
pub fn spawn_blocking<F, R>(f: F) -> JoinHandle<R>
where
    F: FnOnce() -> R + 'static,
    R: 'static,
{
    spawn(async move { f() })
}
