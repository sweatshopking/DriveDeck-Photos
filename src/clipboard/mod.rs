// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Copying photos and files, and taking in those that are pasted or dropped (the window toolkit only
//! copies text). Not on Windows yet, but for dropping files on the window.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub use linux::Clipboard;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Clipboard;

/// A picture that's still being made ready: a paste waits for it. None inside: it can't be read.
#[derive(Default)]
pub struct Later {
    done: Mutex<Option<Option<Arc<Vec<u8>>>>>,
    ready: Condvar,
}

impl Later {
    pub fn set(&self, data: Option<Vec<u8>>) {
        *self.done.lock().unwrap_or_else(|e| e.into_inner()) = Some(data.map(Arc::new));
        self.ready.notify_all();
    }

    #[cfg(target_os = "linux")]
    fn get(&self) -> Option<Arc<Vec<u8>>> {
        let mut d = self.done.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(d) = &*d {
                return d.clone();
            }
            d = self.ready.wait(d).unwrap_or_else(|e| e.into_inner());
        }
    }
}

#[derive(Clone)]
pub enum Content {
    /// A picture, as PNG: every pixel, and nothing about where or when it was taken.
    Picture(Arc<Later>),
    Files(Vec<PathBuf>),
    Text(String),
}
