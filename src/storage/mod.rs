// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! One storage layer, several services (OneDrive, then Nextcloud and Google Photos). Each provider
//! says what it can do (`caps`), and the screens offer only that.

pub mod files;
pub mod onedrive;
pub mod sources;

use drivedeck_core::tr;
use std::path::PathBuf;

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
