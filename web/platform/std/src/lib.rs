//! The standard library as Liana sees it in a browser (`wasm32-unknown-unknown`).
//!
//! There, `std` compiles but its files, clock and process id fail or panic at run time. This crate
//! is `std` with those parts replaced by ones that work in a browser. `liana`, `lianad` and
//! `liana-gui` name it `std` in their browser build (`extern crate liana_web_std as std;` at the
//! end of their `lib.rs`), so upstream code such as `std::fs::read(..)` or
//! `std::time::Instant::now()`, today's and the next release's, works without being edited.
//! Desktop builds don't use this crate.
//!
//! `fs` only has what Liana uses: a function missing here is a compile error in the browser build
//! rather than a failure in front of the user. Add it to `fs.rs`.
//!
//! What it can't replace are the methods of `std::path::Path` that read the disk (`exists`,
//! `is_file`, `canonicalize`): they always fail in browsers. Use [`web::path_exists`].

pub use ::std::*;

#[doc(hidden)]
pub mod browser_files;
pub mod fs;
mod store;

/// `std::time` with the browser's clock (std's `now` panics there).
pub mod time {
    pub use ::std::time::*;
    // The one that iced's timers give in browsers.
    pub use wasmtimer::std::Instant;
    pub use web_time::{SystemTime, SystemTimeError, UNIX_EPOCH};
}

/// `std::process` with an `id` that doesn't panic.
pub mod process {
    pub use ::std::process::*;

    /// Browsers have no process id.
    pub fn id() -> u32 {
        0
    }
}

/// `std::thread` with a `sleep` that doesn't panic.
pub mod thread {
    pub use ::std::thread::*;

    /// Returns at once: a browser tab has a single thread, which can't sleep.
    pub fn sleep(_: std::time::Duration) {}
}

pub mod os {
    pub use ::std::os::*;

    /// Upstream only tells Windows and Unix apart. A browser has no sockets, so connecting fails
    /// like it does when no daemon runs: the GUI then starts its own.
    pub mod unix {
        pub mod net {
            use std::{io, path::Path, time::Duration};

            #[derive(Debug)]
            pub enum UnixStream {}

            impl UnixStream {
                pub fn connect(_: impl AsRef<Path>) -> io::Result<Self> {
                    Err(io::ErrorKind::NotFound.into())
                }
                pub fn set_read_timeout(&self, _: Option<Duration>) -> io::Result<()> {
                    match *self {}
                }
                pub fn set_write_timeout(&self, _: Option<Duration>) -> io::Result<()> {
                    match *self {}
                }
            }
            impl io::Read for UnixStream {
                fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                    match *self {}
                }
            }
            impl io::Write for UnixStream {
                fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                    match *self {}
                }
                fn flush(&mut self) -> io::Result<()> {
                    match *self {}
                }
            }
        }
    }
}

/// What browsers have and `std` doesn't.
pub mod web {
    pub use crate::browser_files;
    pub use async_trait::async_trait;

    use ::std::{io, path::Path, time::Duration};
    use wasm_bindgen::JsCast;

    /// `Path::exists` for the browser's files.
    pub fn path_exists(path: &Path) -> bool {
        crate::fs::exists(path).unwrap_or(false)
    }

    /// Opens a URL in a new tab.
    pub fn open_url(url: &str) -> io::Result<()> {
        web_sys::window()
            .and_then(|w| w.open_with_url_and_target(url, "_blank").ok())
            .map(|_| ())
            .ok_or_else(|| io::Error::other("could not open a new tab"))
    }

    /// Resolves after `duration`, like `tokio::time::sleep`.
    pub async fn sleep(duration: Duration) {
        let ms = duration.as_millis().min(i32::MAX as u128) as i32;
        let promise = js_sys::Promise::new(&mut |resolve, _| {
            if let Some(window) = web_sys::window() {
                let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                    resolve.unchecked_ref(),
                    ms,
                );
            } else {
                // In a worker: use the global setTimeout.
                let global = js_sys::global();
                if let Ok(set_timeout) = js_sys::Reflect::get(&global, &"setTimeout".into()) {
                    if let Some(f) = set_timeout.dyn_ref::<js_sys::Function>() {
                        let _ = f.call2(&global, &resolve, &ms.into());
                    }
                }
            }
        });
        let _ = js_sys::futures::JsFuture::from(promise).await;
    }
}
