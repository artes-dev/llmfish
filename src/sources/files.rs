//! Directory probes stay below the prompt directory and never follow links.
use super::{Catalog, Kind, path_ok};
use std::{
    ffi::CString,
    fs::{self, File},
    os::fd::{AsRawFd, FromRawFd},
    path::Path,
};

pub(super) fn beneath(root: &File, path: &str, dir: bool) -> Option<File> {
    if !path_ok(path) {
        return None;
    }
    let mut parent = root.try_clone().ok()?;
    let mut parts = path.split('/').peekable();
    while let Some(name) = parts.next() {
        let name = CString::new(name).ok()?;
        let mut flags = libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_PATH;
        if dir || parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: parent and the nul-terminated component live through openat.
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return None;
        }
        parent = unsafe { File::from_raw_fd(fd) };
    }
    Some(parent)
}

pub fn parent_query(line: &str) -> Option<&str> {
    let (before, word) = line.rsplit_once(' ')?;
    if !super::path_position(before) {
        return None;
    }
    let word = word.strip_prefix("./").unwrap_or(word);
    let (dir, _) = word.rsplit_once('/')?;
    (dir.len() <= 128 && dir.split('/').count() <= 6 && path_ok(dir)).then_some(dir)
}

pub fn list(cwd: &Path, dir: &str) -> Catalog {
    let mut catalog = Catalog::default();
    let Some(parent) = File::open(cwd)
        .ok()
        .and_then(|root| beneath(&root, dir, true))
    else {
        return catalog;
    };
    if let Ok(entries) = fs::read_dir(format!("/proc/self/fd/{}", parent.as_raw_fd())) {
        for entry in entries.take(256).flatten() {
            let Ok(ty) = entry.file_type() else { continue };
            if !ty.is_dir() && !ty.is_file() {
                continue;
            }
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let value = format!("{dir}/{name}");
            catalog.add(
                if ty.is_dir() {
                    Kind::Directory
                } else {
                    Kind::Nested
                },
                &value,
            );
        }
    }
    catalog
}
