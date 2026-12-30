//! What the browser build adds to the GUI (see web/README.md).
//!
//! Browser code lives in this module, `daemon/web.rs` and the crates in `web/`. Upstream's files
//! only call it, in lines added between upstream's own rather than edits of them, so that changes
//! coming from upstream merge without conflicts.

use std::path::{Path, PathBuf};

/// `Path::exists`, also for the browser's files (std's own can't be replaced there).
pub fn path_exists(path: &Path) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return path.exists();
    #[cfg(target_arch = "wasm32")]
    return liana_web_std::web::path_exists(path);
}

/// `Path::is_file`, also for the browser's files.
pub fn is_file(path: &Path) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return path.is_file();
    #[cfg(target_arch = "wasm32")]
    return std::fs::metadata(path).is_ok_and(|m| m.is_file());
}

/// `Path::canonicalize`. Browser paths are already absolute and have no links.
pub fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    return path.canonicalize();
    #[cfg(target_arch = "wasm32")]
    return Ok(path.to_path_buf());
}

#[cfg(target_arch = "wasm32")]
pub use browser::*;

#[cfg(target_arch = "wasm32")]
pub mod cloud_backup;

/// The pictures of a QR scan, recorded for a bug report. Browsers don't get this far: the camera
/// library runs on a thread, which they refuse, so scanning ends with an error first.
#[cfg(target_arch = "wasm32")]
pub mod recorder {
    use std::{io, path::Path};

    pub const PACKAGE_EXTENSION: &str = "tar.gz";

    pub enum Package {}

    impl Package {
        pub fn create(_: &Path) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }
        pub fn add(&mut self, _: &str, _: &[u8]) -> io::Result<()> {
            match *self {}
        }
        pub fn finish(self) -> io::Result<()> {
            match self {}
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use liana::miniscript::bitcoin::Network;
    use liana_ui::{
        component::{
            badge::Tile,
            button,
            list::{self, EntryAccent},
        },
        widget::{Column, Element},
    };
    pub use liana_web_std::web::browser_files;

    use crate::{
        app::settings,
        dir::LianaDirectory,
        installer::{Context, Message, RemoteBackend},
    };

    /// Whether a wallet was set up on this network, for the launcher.
    pub fn has_existing_wallet(datadir: &LianaDirectory, network: Network) -> bool {
        super::path_exists(
            &datadir
                .path()
                .join(network.to_string())
                .join(settings::SETTINGS_FILE_NAME),
        )
    }

    /// The installer doesn't ask which node to use: it is the one served with the page.
    pub fn use_page_node(mut context: Context) -> Context {
        if matches!(context.remote_backend, RemoteBackend::Undefined) {
            context.remote_backend = RemoteBackend::None;
        }
        context
    }

    /// The wallet import screen's entry restoring from the cloud drive the backups are synced to,
    /// if the page has one, above `next`.
    pub fn with_cloud_restore<'a>(
        accent: Option<EntryAccent>,
        next: Element<'a, Message>,
    ) -> Element<'a, Message> {
        if !browser_files::cloud_available() {
            return next;
        }
        Column::new()
            .spacing(20)
            .push(list::entry_action_accent(
                accent,
                Tile::Import,
                browser_files::cloud_restore_label(),
                Some("Backups made by Liana in the browser"),
                None::<Element<'_, Message>>,
                button::EntryWidth::Standard,
                Some(Message::ImportBackupFromCloud),
            ))
            .push(next)
            .into()
    }
}
