//! Platform layer so the GUI can also be built for web browsers (`wasm32`).
//!
//! On native targets everything here is a plain re-export of what the GUI used before
//! (`tokio::fs`, `tokio::time::sleep`, `async_fd_lock`, `fs2`, `std::fs`), so native builds
//! behave exactly as before. On `wasm32` it provides browser implementations with the same API:
//! a small virtual file system persisted in the browser's `localStorage`, and timers based on
//! `setTimeout`.

#[cfg(not(target_arch = "wasm32"))]
pub use tokio::time::sleep;

/// Timers and clocks (`std::time::Instant` and `SystemTime` panic in browsers).
#[cfg(not(target_arch = "wasm32"))]
pub mod time {
    pub use std::time::{Instant, SystemTime, SystemTimeError, UNIX_EPOCH};
    pub use tokio::time::{error::Elapsed, sleep, timeout};
}

#[cfg(not(target_arch = "wasm32"))]
pub use tokio::{runtime, task};

/// `Send` on native targets; nothing in browsers, where futures run on a single thread.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> MaybeSend for T {}
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T> MaybeSend for T {}

/// Like `Path::exists`, also for the browser's virtual file system.
pub fn path_exists(path: &std::path::Path) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return path.exists();
    #[cfg(target_arch = "wasm32")]
    return std_fs::exists(path).unwrap_or(false);
}

/// Like `lianad::datadir::DataDirectory::init`, also for the browser's virtual file system.
pub fn init_daemon_datadir(
    datadir: &lianad::datadir::DataDirectory,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(not(target_arch = "wasm32"))]
    return datadir.init().map_err(|e| e.into());
    #[cfg(target_arch = "wasm32")]
    return std_fs::create_dir_all(datadir.path()).map_err(|e| e.into());
}

/// Like `Path::canonicalize`. Browser paths are already absolute and have no links.
pub fn canonicalize(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    return path.canonicalize();
    #[cfg(target_arch = "wasm32")]
    return Ok(path.to_path_buf());
}

/// Like `lianad::config::Config::from_file`, also for the browser's virtual file system.
pub fn read_daemon_config(
    path: std::path::PathBuf,
) -> Result<lianad::config::Config, lianad::config::ConfigError> {
    #[cfg(not(target_arch = "wasm32"))]
    return lianad::config::Config::from_file(Some(path));
    #[cfg(target_arch = "wasm32")]
    return {
        use lianad::config::{Config, ConfigError};
        let content = std_fs::read(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ConfigError::FileNotFound,
            _ => ConfigError::ReadingFile(e.to_string()),
        })?;
        let config = toml::from_slice::<Config>(&content)
            .map_err(|e| ConfigError::ReadingFile(format!("Parsing configuration file: {e}")))?;
        config.check()?;
        Ok(config)
    };
}

/// Opens a URL in the system browser (a new tab on the web).
#[cfg(not(target_arch = "wasm32"))]
pub fn open_url(url: &str) -> std::io::Result<()> {
    open::that_detached(url)
}

/// Resolves on Ctrl-C (never in a browser).
#[cfg(not(target_arch = "wasm32"))]
pub async fn ctrl_c() -> std::io::Result<()> {
    tokio::signal::ctrl_c().await
}

#[cfg(not(target_arch = "wasm32"))]
pub use tokio::fs;

#[cfg(not(target_arch = "wasm32"))]
pub use std::fs as std_fs;

#[cfg(not(target_arch = "wasm32"))]
pub use async_fd_lock as fd_lock;

#[cfg(not(target_arch = "wasm32"))]
pub use fs2;

#[cfg(target_arch = "wasm32")]
pub use web::{
    browser_files, ctrl_c, fd_lock, fs, fs2, open_url, runtime, sleep, std_fs, task, time,
};

#[cfg(target_arch = "wasm32")]
mod web {
    use std::{
        cell::RefCell,
        collections::BTreeMap,
        io::{self, Read, Seek, SeekFrom, Write},
        path::{Path, PathBuf},
        pin::Pin,
        task::{Context, Poll},
        time::Duration,
    };

    use base64::Engine;
    use wasm_bindgen::JsCast;

    pub fn open_url(url: &str) -> io::Result<()> {
        web_sys::window()
            .and_then(|w| w.open_with_url_and_target(url, "_blank").ok())
            .map(|_| ())
            .ok_or_else(|| io::Error::other("could not open a new tab"))
    }

    pub async fn ctrl_c() -> io::Result<()> {
        iced::futures::future::pending().await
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
        let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
    }

    pub mod time {
        pub use super::sleep;
        pub use web_time::{Instant, SystemTime, SystemTimeError, UNIX_EPOCH};

        #[derive(Debug, PartialEq, Eq)]
        pub struct Elapsed(());

        impl std::fmt::Display for Elapsed {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "deadline has elapsed")
            }
        }
        impl std::error::Error for Elapsed {}

        /// Like `tokio::time::timeout`.
        pub async fn timeout<F: std::future::Future>(
            duration: std::time::Duration,
            future: F,
        ) -> Result<F::Output, Elapsed> {
            use iced::futures::future::{select, Either};
            let future = std::pin::pin!(future);
            let timer = std::pin::pin!(sleep(duration));
            match select(future, timer).await {
                Either::Left((out, _)) => Ok(out),
                Either::Right(_) => Err(Elapsed(())),
            }
        }
    }

    /// Like `tokio::task`, on the browser's event loop.
    pub mod task {
        use iced::futures::future::{AbortHandle, Abortable};
        use std::{
            future::Future,
            rc::Rc,
            sync::atomic::{AtomicBool, Ordering},
            sync::Arc,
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
            finished: Arc<AtomicBool>,
            _out: std::marker::PhantomData<T>,
        }

        impl<T> JoinHandle<T> {
            pub fn abort(&self) {
                self.abort.abort();
            }
            pub fn is_finished(&self) -> bool {
                self.finished.load(Ordering::SeqCst)
            }
        }

        pub fn spawn<F>(future: F) -> JoinHandle<()>
        where
            F: Future<Output = ()> + 'static,
        {
            let (abort, reg) = AbortHandle::new_pair();
            let finished = Arc::new(AtomicBool::new(false));
            let done = finished.clone();
            let _keep = Rc::new(());
            wasm_bindgen_futures::spawn_local(async move {
                let _ = Abortable::new(future, reg).await;
                done.store(true, Ordering::SeqCst);
            });
            JoinHandle {
                abort,
                finished,
                _out: std::marker::PhantomData,
            }
        }
    }

    /// Stand-in for `tokio::runtime::Handle`. A browser tab cannot block, so `block_on`
    /// only works for futures that complete without waiting; others must become `Task`s.
    pub mod runtime {
        #[derive(Debug, Clone, Copy)]
        pub struct Handle;

        impl Handle {
            pub fn current() -> Self {
                Handle
            }

            pub fn block_on<F: std::future::Future>(&self, future: F) -> F::Output {
                use std::task::{Context, Poll};
                let mut future = std::pin::pin!(future);
                let waker = iced::futures::task::noop_waker();
                let mut cx = Context::from_waker(&waker);
                for _ in 0..1000 {
                    if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
                        return out;
                    }
                }
                panic!("block_on: future did not complete synchronously in the browser");
            }
        }
    }

    const PREFIX: &str = "liana-fs:";

    /// Files kept in memory and mirrored to `localStorage`. Directories are implicit.
    struct Store {
        files: BTreeMap<PathBuf, Vec<u8>>,
        dirs: std::collections::BTreeSet<PathBuf>,
    }

    thread_local! {
        static STORE: RefCell<Store> = RefCell::new(Store::load());
    }

    fn storage() -> Option<web_sys::Storage> {
        web_sys::window().and_then(|w| w.local_storage().ok().flatten())
    }

    impl Store {
        fn load() -> Self {
            let mut files = BTreeMap::new();
            let mut dirs = std::collections::BTreeSet::new();
            if let Some(st) = storage() {
                let len = st.length().unwrap_or(0);
                for i in 0..len {
                    let Ok(Some(key)) = st.key(i) else { continue };
                    if let Some(path) = key.strip_prefix(PREFIX) {
                        if let Ok(Some(v)) = st.get_item(&key) {
                            if let Some(dir) = path.strip_suffix('/') {
                                dirs.insert(PathBuf::from(dir));
                            } else if let Ok(bytes) =
                                base64::engine::general_purpose::STANDARD.decode(v)
                            {
                                files.insert(PathBuf::from(path), bytes);
                            }
                        }
                    }
                }
            }
            Self { files, dirs }
        }

        fn persist(&self, path: &Path) {
            if let Some(st) = storage() {
                let key = format!("{PREFIX}{}", path.display());
                match self.files.get(path) {
                    Some(bytes) => {
                        let _ = st.set_item(
                            &key,
                            &base64::engine::general_purpose::STANDARD.encode(bytes),
                        );
                    }
                    None => {
                        let _ = st.remove_item(&key);
                    }
                }
            }
        }

        fn persist_dir(&self, path: &Path, exists: bool) {
            if let Some(st) = storage() {
                let key = format!("{PREFIX}{}/", path.display());
                if exists {
                    let _ = st.set_item(&key, "");
                } else {
                    let _ = st.remove_item(&key);
                }
            }
        }

        fn is_dir(&self, path: &Path) -> bool {
            self.dirs.contains(path)
                || self.files.keys().any(|p| p.starts_with(path) && p != path)
                || self.dirs.iter().any(|p| p.starts_with(path) && p != path)
        }
    }

    fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
        STORE.with(|s| f(&mut s.borrow_mut()))
    }

    fn not_found(path: &Path) -> io::Error {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} not found", path.display()),
        )
    }

    /// Files from and to the user's device, for import and export: browsers give no file paths.
    pub mod browser_files {
        use super::*;
        use iced::futures::channel::oneshot;
        use wasm_bindgen::{closure::Closure, JsValue};

        /// Files written under this directory are downloaded by the browser (see `std_fs::File`).
        pub const DOWNLOADS: &str = "/downloads";
        /// Files picked by the user are copied under this directory.
        pub const UPLOADS: &str = "/uploads";

        /// Hand these bytes to the browser as a download named `name`.
        pub fn download(name: &str, bytes: &[u8]) {
            if let Err(e) = try_download(name, bytes) {
                tracing::error!("Download of {} failed: {:?}", name, e);
            }
        }

        fn try_download(name: &str, bytes: &[u8]) -> Result<(), JsValue> {
            let window = web_sys::window().ok_or("no window")?;
            let document = window.document().ok_or("no document")?;
            let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
            let blob = web_sys::Blob::new_with_u8_array_sequence(&parts)?;
            let url = web_sys::Url::create_object_url_with_blob(&blob)?;
            let a: web_sys::HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
            a.set_href(&url);
            a.set_download(name);
            a.style().set_property("display", "none")?;
            document.body().ok_or("no body")?.append_child(&a)?;
            a.click();
            a.remove();
            let revoke = Closure::once_into_js(move || {
                let _ = web_sys::Url::revoke_object_url(&url);
            });
            window.set_timeout_with_callback_and_timeout_and_arguments_0(
                revoke.unchecked_ref(),
                60_000,
            )?;
            Ok(())
        }

        /// Ask the user for a file, copy it into the virtual file system and return its path.
        /// `None` if the user cancelled.
        pub async fn pick() -> Option<PathBuf> {
            match try_pick().await {
                Ok(path) => path,
                Err(e) => {
                    tracing::error!("Picking a file failed: {:?}", e);
                    None
                }
            }
        }

        thread_local! {
            static NEXT_PICK_FROM_CLOUD: std::cell::RefCell<Option<String>> =
                const { std::cell::RefCell::new(None) };
        }

        /// The cloud drive bridge of the page (`window.lianaCloud`, see web/app/static/cloud.js),
        /// if the page has one and it is configured.
        fn cloud() -> Option<JsValue> {
            let window: JsValue = web_sys::window()?.into();
            let cloud = js_sys::Reflect::get(&window, &"lianaCloud".into()).ok()?;
            let available = call(&cloud, "available", &[]).ok()?;
            available.is_truthy().then_some(cloud)
        }

        fn call(target: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
            let f: js_sys::Function = js_sys::Reflect::get(target, &method.into())?.dyn_into()?;
            f.apply(target, &args.iter().collect::<js_sys::Array>())
        }

        /// Whether wallet backups can be kept in a cloud drive from this page.
        pub fn cloud_available() -> bool {
            cloud().is_some()
        }

        /// A place backups can be restored from, offered by the page's bridge.
        pub struct RestoreSource {
            pub id: String,
            pub title: String,
            pub subtitle: String,
        }

        /// The places backups can be restored from (`lianaCloud.restoreSources()`), such as
        /// Google Drive, or a file saved to iCloud Drive, Proton Drive or another drive.
        pub fn restore_sources() -> Vec<RestoreSource> {
            let Some(cloud) = cloud() else {
                return Vec::new();
            };
            let Ok(list) = call(&cloud, "restoreSources", &[]) else {
                return Vec::new();
            };
            let get = |v: &JsValue, k: &str| {
                js_sys::Reflect::get(v, &k.into())
                    .ok()
                    .and_then(|v| v.as_string())
                    .unwrap_or_default()
            };
            js_sys::Array::from(&list)
                .iter()
                .map(|v| RestoreSource {
                    id: get(&v, "id"),
                    title: get(&v, "title"),
                    subtitle: get(&v, "subtitle"),
                })
                .collect()
        }

        /// Make the next [`pick`] ask the page's bridge for a backup from `source` (one of
        /// [`restore_sources`]) instead of opening the file picker.
        pub fn pick_next_from_cloud(source: String) {
            NEXT_PICK_FROM_CLOUD.with(|c| *c.borrow_mut() = Some(source));
        }

        /// Hand the latest backup of a wallet to the cloud drive bridge, which keeps it synced.
        pub fn cloud_backup_changed(wallet_id: &str, name: &str, network: &str, json: &str) {
            if let Some(cloud) = cloud() {
                if let Err(e) = call(
                    &cloud,
                    "backupChanged",
                    &[wallet_id.into(), name.into(), network.into(), json.into()],
                ) {
                    tracing::error!("Cloud backup bridge failed: {:?}", e);
                }
            }
        }

        async fn pick_from_cloud(source: String) -> Result<Option<PathBuf>, JsValue> {
            let cloud = cloud().ok_or("no cloud drive configured")?;
            let promise: js_sys::Promise = call(&cloud, "pick", &[source.into()])?.dyn_into()?;
            let picked = wasm_bindgen_futures::JsFuture::from(promise).await?;
            if picked.is_null() || picked.is_undefined() {
                return Ok(None);
            }
            let name = js_sys::Reflect::get(&picked, &"name".into())?
                .as_string()
                .unwrap_or_else(|| "backup.json".to_string());
            let bytes =
                js_sys::Uint8Array::new(&js_sys::Reflect::get(&picked, &"bytes".into())?).to_vec();
            let _ = std_fs::remove_dir_all(UPLOADS);
            let path = Path::new(UPLOADS).join(name.replace('/', "_"));
            std_fs::write(&path, bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
            Ok(Some(path))
        }

        async fn try_pick() -> Result<Option<PathBuf>, JsValue> {
            if let Some(source) = NEXT_PICK_FROM_CLOUD.with(|c| c.borrow_mut().take()) {
                return pick_from_cloud(source).await;
            }
            let document = web_sys::window()
                .and_then(|w| w.document())
                .ok_or("no document")?;
            let input: web_sys::HtmlInputElement = document.create_element("input")?.dyn_into()?;
            input.set_type("file");
            input.style().set_property("display", "none")?;
            document.body().ok_or("no body")?.append_child(&input)?;

            let (sender, receiver) = oneshot::channel::<()>();
            let sender = std::rc::Rc::new(RefCell::new(Some(sender)));
            for event in ["change", "cancel"] {
                let sender = sender.clone();
                let done = Closure::<dyn FnMut()>::new(move || {
                    if let Some(s) = sender.borrow_mut().take() {
                        let _ = s.send(());
                    }
                });
                input.add_event_listener_with_callback(event, done.as_ref().unchecked_ref())?;
                done.forget();
            }
            input.click();
            let _ = receiver.await;
            input.remove();

            let Some(file) = input.files().and_then(|files| files.get(0)) else {
                return Ok(None);
            };
            let buffer = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await?;
            let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
            let _ = std_fs::remove_dir_all(UPLOADS);
            let path = Path::new(UPLOADS).join(file.name().replace('/', "_"));
            std_fs::write(&path, bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
            Ok(Some(path))
        }
    }

    /// Synchronous file system API, a subset of `std::fs`.
    pub mod std_fs {
        use super::*;

        pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
            let path = path.as_ref();
            with_store(|s| s.files.get(path).cloned()).ok_or_else(|| not_found(path))
        }

        pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
            String::from_utf8(read(path)?)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
        }

        pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
            let path = path.as_ref().to_path_buf();
            with_store(|s| {
                s.files.insert(path.clone(), contents.as_ref().to_vec());
                s.persist(&path);
            });
            Ok(())
        }

        pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
            let path = path.as_ref();
            with_store(|s| {
                if s.files.remove(path).is_some() {
                    s.persist(path);
                    Ok(())
                } else {
                    Err(not_found(path))
                }
            })
        }

        pub fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
            let path = path.as_ref().to_path_buf();
            with_store(|s| {
                if s.dirs.insert(path.clone()) {
                    s.persist_dir(&path, true);
                }
            });
            Ok(())
        }

        pub fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
            create_dir_all(path)
        }

        pub fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
            let path = path.as_ref();
            with_store(|s| {
                if !s.is_dir(path) {
                    return Err(not_found(path));
                }
                let files: Vec<PathBuf> = s
                    .files
                    .keys()
                    .filter(|p| p.starts_with(path))
                    .cloned()
                    .collect();
                for f in files {
                    s.files.remove(&f);
                    s.persist(&f);
                }
                let dirs: Vec<PathBuf> = s
                    .dirs
                    .iter()
                    .filter(|p| p.starts_with(path))
                    .cloned()
                    .collect();
                for d in dirs {
                    s.dirs.remove(&d);
                    s.persist_dir(&d, false);
                }
                Ok(())
            })
        }

        pub fn remove_dir(path: impl AsRef<Path>) -> io::Result<()> {
            remove_dir_all(path)
        }

        pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
            let (from, to) = (from.as_ref(), to.as_ref().to_path_buf());
            with_store(|s| {
                let bytes = s.files.remove(from).ok_or_else(|| not_found(from))?;
                s.persist(from);
                s.files.insert(to.clone(), bytes);
                s.persist(&to);
                Ok(())
            })
        }

        pub fn exists(path: impl AsRef<Path>) -> io::Result<bool> {
            let path = path.as_ref();
            Ok(with_store(|s| s.files.contains_key(path) || s.is_dir(path)))
        }

        pub fn metadata(path: impl AsRef<Path>) -> io::Result<FileType> {
            let path = path.as_ref();
            with_store(|s| {
                if s.files.contains_key(path) {
                    Ok(FileType(false))
                } else if s.is_dir(path) {
                    Ok(FileType(true))
                } else {
                    Err(not_found(path))
                }
            })
        }

        pub fn is_file(path: impl AsRef<Path>) -> bool {
            let path = path.as_ref();
            with_store(|s| s.files.contains_key(path))
        }

        pub fn is_dir(path: impl AsRef<Path>) -> bool {
            let path = path.as_ref();
            with_store(|s| s.is_dir(path))
        }

        /// Entry returned by [`read_dir`].
        #[derive(Debug, Clone)]
        pub struct DirEntry {
            path: PathBuf,
            is_dir: bool,
        }

        impl DirEntry {
            pub fn path(&self) -> PathBuf {
                self.path.clone()
            }
            pub fn file_name(&self) -> std::ffi::OsString {
                self.path
                    .file_name()
                    .map(|n| n.to_owned())
                    .unwrap_or_default()
            }
            pub fn file_type(&self) -> io::Result<FileType> {
                Ok(FileType(self.is_dir))
            }
            pub fn metadata(&self) -> io::Result<FileType> {
                Ok(FileType(self.is_dir))
            }
        }

        #[derive(Debug, Clone, Copy)]
        pub struct FileType(bool);
        impl FileType {
            pub fn is_dir(&self) -> bool {
                self.0
            }
            pub fn is_file(&self) -> bool {
                !self.0
            }
        }

        pub fn read_dir(
            path: impl AsRef<Path>,
        ) -> io::Result<std::vec::IntoIter<io::Result<DirEntry>>> {
            let path = path.as_ref();
            with_store(|s| {
                if !s.is_dir(path) {
                    return Err(not_found(path));
                }
                let mut children = std::collections::BTreeMap::new();
                for p in s.files.keys().chain(s.dirs.iter()) {
                    if let Ok(rest) = p.strip_prefix(path) {
                        if let Some(first) = rest.components().next() {
                            let child = path.join(first);
                            let is_dir = rest.components().count() > 1 || s.dirs.contains(p);
                            let e = children.entry(child).or_insert(false);
                            *e |= is_dir;
                        }
                    }
                }
                Ok(children
                    .into_iter()
                    .map(|(path, is_dir)| Ok(DirEntry { path, is_dir }))
                    .collect::<Vec<_>>()
                    .into_iter())
            })
        }

        /// In-memory file handle; writes go to storage immediately.
        #[derive(Debug)]
        pub struct File {
            path: PathBuf,
            pos: usize,
            buf: Vec<u8>,
            write: bool,
        }

        impl File {
            pub fn open(path: impl AsRef<Path>) -> io::Result<File> {
                OpenOptions::new().read(true).open(path)
            }
            pub fn create(path: impl AsRef<Path>) -> io::Result<File> {
                OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(path)
            }
            pub fn set_len(&mut self, len: u64) -> io::Result<()> {
                self.buf.resize(len as usize, 0);
                self.flush()
            }
            pub fn sync_all(&self) -> io::Result<()> {
                Ok(())
            }
        }

        impl Drop for File {
            // A file written under `browser_files::DOWNLOADS` is handed to the browser as a
            // download once written, then removed.
            fn drop(&mut self) {
                if self.write && self.path.starts_with(super::browser_files::DOWNLOADS) {
                    let name = self
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "liana-export".to_string());
                    super::browser_files::download(&name, &self.buf);
                    let _ = remove_file(&self.path);
                }
            }
        }

        impl Read for File {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                let n = out.len().min(self.buf.len().saturating_sub(self.pos));
                out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
                self.pos += n;
                Ok(n)
            }
        }

        impl Write for File {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                if !self.write {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, "read-only"));
                }
                let end = self.pos + data.len();
                if end > self.buf.len() {
                    self.buf.resize(end, 0);
                }
                self.buf[self.pos..end].copy_from_slice(data);
                self.pos = end;
                self.flush()?;
                Ok(data.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                if self.write {
                    write(&self.path, &self.buf)?;
                }
                Ok(())
            }
        }

        impl Seek for File {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                let new = match pos {
                    SeekFrom::Start(p) => p as i64,
                    SeekFrom::End(d) => self.buf.len() as i64 + d,
                    SeekFrom::Current(d) => self.pos as i64 + d,
                };
                if new < 0 {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "negative seek"));
                }
                self.pos = new as usize;
                Ok(self.pos as u64)
            }
        }

        #[derive(Debug, Clone, Default)]
        pub struct OpenOptions {
            read: bool,
            write: bool,
            append: bool,
            create: bool,
            create_new: bool,
            truncate: bool,
        }

        impl OpenOptions {
            pub fn new() -> Self {
                Self::default()
            }
            pub fn read(&mut self, v: bool) -> &mut Self {
                self.read = v;
                self
            }
            pub fn write(&mut self, v: bool) -> &mut Self {
                self.write = v;
                self
            }
            pub fn append(&mut self, v: bool) -> &mut Self {
                self.append = v;
                self.write |= v;
                self
            }
            pub fn create(&mut self, v: bool) -> &mut Self {
                self.create = v;
                self
            }
            pub fn create_new(&mut self, v: bool) -> &mut Self {
                self.create_new = v;
                self
            }
            pub fn truncate(&mut self, v: bool) -> &mut Self {
                self.truncate = v;
                self
            }
            pub fn open(&self, path: impl AsRef<Path>) -> io::Result<File> {
                let path = path.as_ref().to_path_buf();
                let existing = with_store(|s| s.files.get(&path).cloned());
                let buf = match existing {
                    Some(_) if self.create_new => {
                        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "file exists"))
                    }
                    Some(b) if !self.truncate => b,
                    Some(_) => Vec::new(),
                    None if self.create || self.create_new => {
                        write(&path, [])?;
                        Vec::new()
                    }
                    None => return Err(not_found(&path)),
                };
                let pos = if self.append { buf.len() } else { 0 };
                let mut f = File {
                    path,
                    pos,
                    buf,
                    write: self.write,
                };
                if self.truncate && self.write {
                    f.flush()?;
                }
                Ok(f)
            }
        }
    }

    /// Asynchronous file system API, the subset of `tokio::fs` the GUI uses.
    pub mod fs {
        pub use super::std_fs::OpenOptions as StdOpenOptions;
        use super::*;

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

        impl tokio::io::AsyncRead for File {
            fn poll_read(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
                buf: &mut tokio::io::ReadBuf<'_>,
            ) -> Poll<io::Result<()>> {
                let this = self.get_mut();
                let n = this.0.read(buf.initialize_unfilled())?;
                buf.advance(n);
                Poll::Ready(Ok(()))
            }
        }

        impl tokio::io::AsyncWrite for File {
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

        impl tokio::io::AsyncSeek for File {
            fn start_seek(self: Pin<&mut Self>, pos: SeekFrom) -> io::Result<()> {
                self.get_mut().0.seek(pos).map(|_| ())
            }
            fn poll_complete(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<u64>> {
                let this = self.get_mut();
                Poll::Ready(this.0.stream_position())
            }
        }
    }

    /// Browser stand-in for `async_fd_lock`: a browser tab is single-threaded, and
    /// `localStorage` writes are atomic per file, so the lock only wraps the handle.
    pub mod fd_lock {
        use super::*;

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
        impl LockWrite for super::fs::File {}
    }

    /// Browser stand-in for `fs2`: locks are no-ops (see [`fd_lock`]).
    pub mod fs2 {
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
        impl FileExt for super::std_fs::File {}
        impl FileExt for std::fs::File {}

        pub fn lock_contended_error() -> io::Error {
            io::Error::from(io::ErrorKind::WouldBlock)
        }
    }
}
