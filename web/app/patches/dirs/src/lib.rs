//! `dirs` for browsers, the part of it that Liana uses. Liana refuses to read a wallet's
//! configuration when there is no such directory, even if it is told where the file is.

use std::path::PathBuf;

pub fn home_dir() -> Option<PathBuf> {
    Some("/".into())
}

pub fn config_dir() -> Option<PathBuf> {
    Some("/".into())
}
