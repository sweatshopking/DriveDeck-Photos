// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The rest of the desktop: the file manager.

use std::path::Path;

/// Shows a file or folder in the file manager, picked out in its folder. Where no file manager
/// answers to that, its folder is opened instead. It can take a moment: never on the window's thread.
pub fn show_in_file_manager(path: &Path) {
    let Ok(uri) = url::Url::from_file_path(path) else {
        return;
    };
    let shown = zbus::blocking::Connection::session().is_ok_and(|c| {
        c.call_method(
            Some("org.freedesktop.FileManager1"),
            "/org/freedesktop/FileManager1",
            Some("org.freedesktop.FileManager1"),
            "ShowItems",
            &(vec![uri.as_str()], ""),
        )
        .is_ok()
    });
    if !shown && let Some(dir) = path.parent() {
        let _ = std::process::Command::new("xdg-open").arg(dir).status();
    }
}
