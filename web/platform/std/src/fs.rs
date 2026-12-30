//! `std::fs` for browsers, the part of it that Liana uses.

use crate::store::{not_found, with_store};
use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    with_store(|s| s.files.get(path).cloned()).ok_or_else(|| not_found(path))
}

pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    String::from_utf8(read(path)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Where `liana::signer` keeps the seeds of hot keys.
const SEEDS: &str = "mnemonics";

/// Files that must not be kept in the browser:
/// - Seeds. The screens offer no hot keys in browsers; this holds even if one does by mistake.
/// - Logs. They would fill up the storage that the wallet's own files need, and the browser's
///   console has them.
fn check_allowed(path: &Path) -> io::Result<()> {
    if path.iter().any(|part| part == SEEDS) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "hot keys are not stored in browsers",
        ));
    }
    if path.extension().is_some_and(|extension| extension == "log") {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "logs are not stored in browsers",
        ));
    }
    Ok(())
}

pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref().to_path_buf();
    check_allowed(&path)?;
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
    check_allowed(&path)?;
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
    check_allowed(&to)?;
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

pub fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    let path = path.as_ref();
    with_store(|s| match s.files.get(path) {
        Some(file) => Ok(Metadata {
            is_dir: false,
            len: file.len() as u64,
        }),
        None if s.is_dir(path) => Ok(Metadata {
            is_dir: true,
            len: 0,
        }),
        None => Err(not_found(path)),
    })
}

#[derive(Debug, Clone, Copy)]
pub struct Metadata {
    is_dir: bool,
    len: u64,
}

impl Metadata {
    pub fn is_dir(&self) -> bool {
        self.is_dir
    }
    pub fn is_file(&self) -> bool {
        !self.is_dir
    }
    #[allow(clippy::len_without_is_empty)] // As in std.
    pub fn len(&self) -> u64 {
        self.len
    }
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
    pub fn metadata(&self) -> io::Result<Metadata> {
        metadata(&self.path)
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

pub fn read_dir(path: impl AsRef<Path>) -> io::Result<std::vec::IntoIter<io::Result<DirEntry>>> {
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

/// In-memory file handle; writes go to storage immediately. Like std's, it can also be read, written
/// and moved through a shared reference.
#[derive(Debug)]
pub struct File {
    path: PathBuf,
    write: bool,
    inner: Mutex<Inner>,
}

#[derive(Debug)]
struct Inner {
    pos: usize,
    buf: Vec<u8>,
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
    pub fn metadata(&self) -> io::Result<Metadata> {
        Ok(Metadata {
            is_dir: false,
            len: self.inner().buf.len() as u64,
        })
    }
    pub fn set_len(&self, len: u64) -> io::Result<()> {
        self.inner().buf.resize(len as usize, 0);
        self.save()
    }
    pub fn sync_all(&self) -> io::Result<()> {
        Ok(())
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("no panic while it is held")
    }
    fn save(&self) -> io::Result<()> {
        if self.write {
            write(&self.path, &self.inner().buf)?;
        }
        Ok(())
    }
}

impl Drop for File {
    // A file written under `browser_files::DOWNLOADS` is handed to the browser as a
    // download once written, then removed.
    fn drop(&mut self) {
        if self.write && self.path.starts_with(crate::browser_files::DOWNLOADS) {
            let name = self
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "liana-export".to_string());
            crate::browser_files::download(&name, &self.inner().buf);
            let _ = remove_file(&self.path);
        }
    }
}

impl Read for &File {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut f = self.inner();
        let n = out.len().min(f.buf.len().saturating_sub(f.pos));
        out[..n].copy_from_slice(&f.buf[f.pos..f.pos + n]);
        f.pos += n;
        Ok(n)
    }
}

impl Write for &File {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if !self.write {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "read-only"));
        }
        {
            let mut f = self.inner();
            let (start, end) = (f.pos, f.pos + data.len());
            if end > f.buf.len() {
                f.buf.resize(end, 0);
            }
            f.buf[start..end].copy_from_slice(data);
            f.pos = end;
        }
        self.save()?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.save()
    }
}

impl Seek for &File {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let mut f = self.inner();
        let new = match pos {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::End(d) => f.buf.len() as i64 + d,
            SeekFrom::Current(d) => f.pos as i64 + d,
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "negative seek"));
        }
        f.pos = new as usize;
        Ok(f.pos as u64)
    }
}

impl Read for File {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        (&*self).read(out)
    }
}

impl Write for File {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        (&*self).write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        (&*self).flush()
    }
}

impl Seek for File {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        (&*self).seek(pos)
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
        let f = File {
            path,
            write: self.write,
            inner: Mutex::new(Inner { pos, buf }),
        };
        if self.truncate && self.write {
            f.save()?;
        }
        Ok(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_read_back_listed_and_removed() {
        create_dir_all("/liana/signet").unwrap();
        write("/liana/signet/settings.json", b"{}").unwrap();
        assert_eq!(read_to_string("/liana/signet/settings.json").unwrap(), "{}");
        assert!(exists("/liana").unwrap());
        assert_eq!(read_dir("/liana/signet").unwrap().count(), 1);

        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/liana/signet/settings.json")
            .unwrap();
        file.write_all(b"[1]").unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        let mut content = String::new();
        file.read_to_string(&mut content).unwrap();
        assert_eq!(content, "[1]");

        remove_dir_all("/liana").unwrap();
        let missing = read("/liana/signet/settings.json").unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn seeds_are_never_stored() {
        let seed = "/liana/signet/mnemonics/mnemonic-aabbccdd.txt";
        let refused = |r: io::Result<()>| {
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        };
        refused(create_dir_all("/liana/signet/mnemonics"));
        refused(write(seed, b"abandon"));
        refused(File::create(seed).map(|_| ()));
        refused(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(seed)
                .map(|_| ()),
        );
        write("/other", b"abandon").unwrap();
        refused(rename("/other", seed));
        assert!(!exists(seed).unwrap());
    }

    #[test]
    fn logs_are_not_stored() {
        let log = File::create("/liana/liana-gui.log").unwrap_err();
        assert_eq!(log.kind(), io::ErrorKind::PermissionDenied);
        assert!(!exists("/liana/liana-gui.log").unwrap());
    }

    #[test]
    fn a_file_shorter_than_before_keeps_nothing_of_the_old_one() {
        write("/settings.json", b"a long content").unwrap();
        let mut file = OpenOptions::new()
            .write(true)
            .open("/settings.json")
            .unwrap();
        file.write_all(b"short").unwrap();
        file.set_len(5).unwrap();
        assert_eq!(file.metadata().unwrap().len(), 5);
        assert_eq!(read("/settings.json").unwrap(), b"short");
    }
}
