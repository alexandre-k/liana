//! `tokio::fs`, the part of it that Liana uses, on the browser's files.

use liana_web_std::fs as std_fs;
use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    pin::Pin,
    task::{Context, Poll},
};

pub async fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    std_fs::read(path)
}
pub async fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    std_fs::read_to_string(path)
}
pub async fn write(path: impl AsRef<Path>, c: impl AsRef<[u8]>) -> io::Result<()> {
    std_fs::write(path, c)
}
pub async fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    std_fs::remove_file(path)
}
pub async fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    std_fs::remove_dir_all(path)
}
pub async fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    std_fs::create_dir_all(path)
}
pub async fn try_exists(path: impl AsRef<Path>) -> io::Result<bool> {
    std_fs::exists(path)
}
pub async fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    std_fs::rename(from, to)
}

/// Async file handle backed by [`std_fs::File`].
#[derive(Debug)]
pub struct File(std_fs::File);

impl File {
    pub async fn set_len(&mut self, len: u64) -> io::Result<()> {
        self.0.set_len(len)
    }
}

#[derive(Debug, Clone, Default)]
pub struct OpenOptions(std_fs::OpenOptions);

impl OpenOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn read(&mut self, v: bool) -> &mut Self {
        self.0.read(v);
        self
    }
    pub fn write(&mut self, v: bool) -> &mut Self {
        self.0.write(v);
        self
    }
    pub fn append(&mut self, v: bool) -> &mut Self {
        self.0.append(v);
        self
    }
    pub fn create(&mut self, v: bool) -> &mut Self {
        self.0.create(v);
        self
    }
    pub fn truncate(&mut self, v: bool) -> &mut Self {
        self.0.truncate(v);
        self
    }
    pub async fn open(&self, path: impl AsRef<Path>) -> io::Result<File> {
        self.0.open(path).map(File)
    }
}

impl crate::io::AsyncRead for File {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut crate::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let n = this.0.read(buf.initialize_unfilled())?;
        buf.advance(n);
        Poll::Ready(Ok(()))
    }
}

impl crate::io::AsyncWrite for File {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(self.get_mut().0.write(data))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(self.get_mut().0.flush())
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl crate::io::AsyncSeek for File {
    fn start_seek(self: Pin<&mut Self>, pos: SeekFrom) -> io::Result<()> {
        self.get_mut().0.seek(pos).map(|_| ())
    }
    fn poll_complete(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<u64>> {
        let this = self.get_mut();
        Poll::Ready(this.0.stream_position())
    }
}
