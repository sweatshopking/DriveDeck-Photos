// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! One storage layer, several services (OneDrive and Nextcloud). Each provider says what it can do
//! (`caps`), and the screens offer only that.

pub mod files;
pub mod nextcloud;
pub mod onedrive;
pub mod sources;

use drivedeck_core::tr;
use std::path::{Component, Path, PathBuf};

/// Whether an account on a Nextcloud server can be added. (Not on Windows yet: docs/port-plan.md, stage 5.)
pub const NEXTCLOUD: bool = cfg!(not(windows));
/// Whether someone can sign in to OneDrive here. (Not on Windows: its own program syncs the folder.)
pub const ONEDRIVE_SIGN_IN: bool = cfg!(not(windows));

/// Every account there is, turned on in Photos or not: DriveDeck's, and those on Nextcloud servers.
pub fn accounts() -> Vec<sources::Source> {
    let mut all = onedrive::accounts();
    all.extend(nextcloud::accounts());
    all
}

/// A path inside an account or folder as the library calls it: with "/" between folders on every
/// system. (Whatever isn't a plain name in it is left out: the ones that come here have none.)
pub fn key(rel: &Path) -> String {
    let mut out = String::new();
    for c in rel.components() {
        if let Component::Normal(c) = c {
            if !out.is_empty() {
                out.push('/');
            }
            out.push_str(&c.to_string_lossy());
        }
    }
    out
}

/// With links followed, so two ways to one folder are the same; as it is when it isn't there. (Windows'
/// own answer starts with "\\?\", which no other path does: it's taken off where it isn't needed.)
pub fn real(p: &Path) -> PathBuf {
    #[cfg(windows)]
    let real = dunce::canonicalize(p);
    #[cfg(not(windows))]
    let real = p.canonicalize();
    real.unwrap_or_else(|_| p.to_path_buf())
}

/// Where the files of an account that isn't kept on this computer would be. Nothing ever is.
pub fn empty_place(account: &str) -> PathBuf {
    empty_places().join(format!("{:x}", md5::compute(account)))
}

fn empty_places() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/online-only")
}

/// Is that such a place? (Nothing in it means nothing: its photos are only online.)
pub fn only_online(root: &Path) -> bool {
    root.starts_with(empty_places())
}

/// A text that speaks of OneDrive, said of the service this account is with.
pub fn said_of(account: &str, text: String) -> String {
    match drivedeck_core::nextcloud::is_id(account) {
        true => drivedeck_core::nextcloud::named(&text),
        false => text,
    }
}

/// The same for several accounts: each service's own when they're with one, and both names when not.
pub fn said_of_all<'a>(accounts: impl IntoIterator<Item = &'a str>, text: String) -> String {
    let (mut own, mut microsoft) = (false, false);
    for a in accounts
        .into_iter()
        .filter(|a| sources::added_folder(a).is_none())
    {
        let is = drivedeck_core::nextcloud::is_id(a);
        own |= is;
        microsoft |= !is;
    }
    match (own, microsoft) {
        (true, false) => drivedeck_core::nextcloud::named(&text),
        // (as one word: it's read, and bent, like the second)
        (true, true) => {
            drivedeck_core::nextcloud::named(&text).replace("Nextcloud", "OneDrive/Nextcloud")
        }
        _ => text,
    }
}

/// What a service can do. The screens offer only what the current one can.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Caps {
    pub list: bool,
    /// Move to another folder, and rename.
    pub move_rename: bool,
    /// Delete into the service's own recycle bin (never for good).
    pub delete_to_bin: bool,
    /// Bring back from that bin.
    pub restore: bool,
    /// Keep the original as an earlier version when an edit is saved.
    pub versions: bool,
    /// Save an edited picture back.
    pub upload_edit: bool,
}

/// One photo or video as the service lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Its path inside the service, with `/` between folders: the library's key for it.
    pub path: String,
    pub size: u64,
    /// Last changed, Unix seconds.
    pub modified: i64,
    /// The file on this computer, when there is one (a synced folder).
    pub local: Option<PathBuf>,
    /// The service's own id, when it has one (OneDrive item id).
    pub remote_id: Option<String>,
    pub video: bool,
}

#[derive(Debug)]
pub enum Error {
    /// The service can't do this (see `caps`).
    Unsupported,
    Io(std::io::Error),
    /// The service said no, in words for the user.
    Service(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Unsupported => f.write_str(&tr!("This service can't do that.")),
            Error::Io(e) => write!(f, "{e}"),
            Error::Service(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub trait Storage: Send + Sync {
    /// Stable id for the library: the account's key (a DriveDeck config folder, a server URL…).
    fn id(&self) -> &str;
    /// The name people know it by ("OneDrive – Personal").
    fn name(&self) -> &str;
    fn caps(&self) -> Caps;
    /// Every photo and video it holds. Says which folders ("Trips/", or "" for all of it) couldn't
    /// be read: what was in them is unknown, not gone.
    fn list(&self, visit: &mut dyn FnMut(Entry)) -> Result<Vec<String>>;

    /// Folders in it that are left out ("Trips/"): `list` passes them by.
    fn skipped(&self) -> &[String] {
        &[]
    }

    /// Moves or renames (`to` is a full path inside the service).
    fn rename(&self, _entry: &Entry, _to: &str) -> Result<Entry> {
        Err(Error::Unsupported)
    }
    /// Into the service's recycle bin: never removed for good here.
    fn delete(&self, _entry: &Entry) -> Result<()> {
        Err(Error::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_slashes_everywhere() {
        let p = Path::new("Trips").join("Été 50%").join("a.jpg");
        assert_eq!(key(&p), "Trips/Été 50%/a.jpg");
        assert_eq!(key(Path::new("a.jpg")), "a.jpg");
        assert_eq!(key(Path::new("")), "");
        assert_eq!(key(Path::new("Trips/")), "Trips");
        // (and one of these leads to the same file again)
        assert_eq!(Path::new("/x").join(key(&p)), Path::new("/x").join(&p));
    }

    #[test]
    fn a_real_path_is_one_like_others() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("Zoë")).unwrap();
        let r = real(&d.path().join("Zoë"));
        assert!(r.is_dir() && r.is_absolute());
        assert!(!r.to_string_lossy().starts_with(r"\\?\"), "{}", r.display());
        assert_eq!(real(&r), r);
        let gone = d.path().join("gone");
        assert_eq!(real(&gone), gone);
    }
}
