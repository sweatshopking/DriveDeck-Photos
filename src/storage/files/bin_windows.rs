// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Recycle Bin of Windows. Not there yet (docs/port-plan.md, 3.3): until it is, nothing is deleted.

use std::io::{ErrorKind, Result};
use std::path::{Path, PathBuf};

/// A file in the Recycle Bin, and where it was.
#[derive(Debug, Clone)]
pub struct Trashed {
    pub original: PathBuf,
    pub file: PathBuf,
}

/// (Windows finds it by itself.)
pub fn home_trash() -> PathBuf {
    PathBuf::new()
}

pub fn trash(_: &Path, _: &Path, _: &Path) -> Result<Trashed> {
    Err(ErrorKind::Unsupported.into())
}

pub fn restore(_: &Trashed, _: Option<&str>) -> Result<PathBuf> {
    Err(ErrorKind::Unsupported.into())
}

pub fn trashed(_: &[PathBuf], _: &Path) -> Vec<(Trashed, Option<chrono::NaiveDateTime>)> {
    Vec::new()
}

/// (What Explorer shows beside a file is in the file itself.)
pub(super) fn same_notes(_: &std::fs::File, _: &std::fs::File) {}
