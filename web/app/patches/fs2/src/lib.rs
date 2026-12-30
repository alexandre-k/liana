//! `fs2` for browsers: a browser tab is single-threaded, so locks are no-ops.

use std::io;

pub trait FileExt {
    fn lock_exclusive(&self) -> io::Result<()> {
        Ok(())
    }
    fn try_lock_exclusive(&self) -> io::Result<()> {
        Ok(())
    }
    fn lock_shared(&self) -> io::Result<()> {
        Ok(())
    }
    fn unlock(&self) -> io::Result<()> {
        Ok(())
    }
}
impl FileExt for liana_web_std::fs::File {}
impl FileExt for std::fs::File {}

pub fn lock_contended_error() -> io::Error {
    io::Error::from(io::ErrorKind::WouldBlock)
}
