//! `rfd` for browsers, the part of it that Liana uses. Browsers give no file paths: exports are
//! written to a directory whose files the browser downloads, and imports are copied from the file
//! the user picks.

use liana_web_std::web::browser_files;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct AsyncFileDialog {
    file_name: String,
}

impl AsyncFileDialog {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_title(self, _: impl Into<String>) -> Self {
        self
    }
    pub fn set_file_name(mut self, name: impl Into<String>) -> Self {
        self.file_name = name.into();
        self
    }
    pub async fn save_file(self) -> Option<FileHandle> {
        Some(FileHandle(
            Path::new(browser_files::DOWNLOADS).join(self.file_name),
        ))
    }
    pub async fn pick_file(self) -> Option<FileHandle> {
        browser_files::pick().await.map(FileHandle)
    }
}

#[derive(Debug, Clone)]
pub struct FileHandle(PathBuf);

impl FileHandle {
    pub fn path(&self) -> &Path {
        &self.0
    }
}
