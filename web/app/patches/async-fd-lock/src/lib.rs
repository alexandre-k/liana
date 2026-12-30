//! `async_fd_lock` for browsers: a browser tab is single-threaded, and `localStorage` writes are
//! atomic per file, so the lock only wraps the handle.

use std::{
    io::{self, SeekFrom},
    pin::Pin,
    task::{Context, Poll},
};

#[derive(Debug)]
pub struct RwLockWriteGuard<T>(T);

impl<T> RwLockWriteGuard<T> {
    pub fn inner(&self) -> &T {
        &self.0
    }
    pub fn inner_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T> std::ops::Deref for RwLockWriteGuard<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T> std::ops::DerefMut for RwLockWriteGuard<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for RwLockWriteGuard<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_read(cx, buf)
    }
}
impl<T: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for RwLockWriteGuard<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().0).poll_write(cx, data)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_shutdown(cx)
    }
}
impl<T: tokio::io::AsyncSeek + Unpin> tokio::io::AsyncSeek for RwLockWriteGuard<T> {
    fn start_seek(self: Pin<&mut Self>, pos: SeekFrom) -> io::Result<()> {
        Pin::new(&mut self.get_mut().0).start_seek(pos)
    }
    fn poll_complete(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<u64>> {
        Pin::new(&mut self.get_mut().0).poll_complete(cx)
    }
}

pub trait LockWrite: Sized {
    #[allow(async_fn_in_trait)]
    async fn lock_write(self) -> Result<RwLockWriteGuard<Self>, io::Error> {
        Ok(RwLockWriteGuard(self))
    }
}
impl LockWrite for tokio::fs::File {}
