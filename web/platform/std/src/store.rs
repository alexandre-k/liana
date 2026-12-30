//! The browser's files: kept in memory and mirrored to `localStorage`.

use base64::Engine;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

const PREFIX: &str = "liana-fs:";

/// Files kept in memory and mirrored to `localStorage`. Directories are implicit.
pub(crate) struct Store {
    pub files: BTreeMap<PathBuf, Vec<u8>>,
    pub dirs: std::collections::BTreeSet<PathBuf>,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::load());
}

#[cfg(not(target_arch = "wasm32"))] // The unit tests: memory only.
fn storage() -> Option<web_sys::Storage> {
    None
}

#[cfg(target_arch = "wasm32")]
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

    pub fn persist(&self, path: &Path) {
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

    pub fn persist_dir(&self, path: &Path, exists: bool) {
        if let Some(st) = storage() {
            let key = format!("{PREFIX}{}/", path.display());
            if exists {
                let _ = st.set_item(&key, "");
            } else {
                let _ = st.remove_item(&key);
            }
        }
    }

    pub fn is_dir(&self, path: &Path) -> bool {
        self.dirs.contains(path)
            || self.files.keys().any(|p| p.starts_with(path) && p != path)
            || self.dirs.iter().any(|p| p.starts_with(path) && p != path)
    }
}

pub(crate) fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    STORE.with(|s| f(&mut s.borrow_mut()))
}

pub(crate) fn not_found(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("{} not found", path.display()),
    )
}
