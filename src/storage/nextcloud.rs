// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Accounts on Nextcloud servers, as Photos looks at them. When Nextcloud's own app keeps all of one on
//! this computer, its files are looked at there, as OneDrive's are; what isn't here is only online.

use drivedeck_core::nextcloud::{self as nc, Account};

use super::sources::Source;

/// Every account that's connected, for both apps.
pub fn accounts() -> Vec<Source> {
    let all = nc::accounts();
    all.iter()
        .map(|a| Source {
            id: a.id(),
            name: shown_name(a, &all),
            root: nc::synced_folder(a).unwrap_or_else(|| super::empty_place(&a.id())),
            skip: Vec::new(),
            hidden: false,
        })
        .collect()
}

/// "Nextcloud", and what sets it apart when there are more.
fn shown_name(a: &Account, all: &[Account]) -> String {
    let same = |b: &&Account| b.host() == a.host();
    match (all.len(), all.iter().filter(same).count()) {
        (..=1, _) => "Nextcloud".into(),
        (_, 1) => format!("Nextcloud ({})", a.host()),
        _ => format!("Nextcloud ({}, {})", a.host(), a.user),
    }
}
