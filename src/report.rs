// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! "Report a bug": opens a new report on GitHub with what helps to find it, for the user to read,
//! finish and send themselves. Nothing of the user's is in it: no names, files, places or accounts.

use crate::need::{Kind, works};

/// What goes along, one thing a line.
pub fn details() -> String {
    let env = |n: &str| std::env::var(n).unwrap_or_else(|_| "unknown".into());
    let (system, desktop) = match cfg!(windows) {
        true => (windows(), "Windows".into()),
        false => {
            let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
            let desktop = ["XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE"].map(env);
            (system(&os), desktop.join(", "))
        }
    };
    let yes = |there: bool| if there { "yes" } else { "no" };
    let package = if std::env::var_os("APPIMAGE").is_some() {
        " (AppImage)"
    } else {
        ""
    };
    format!(
        "DriveDeck Photos {}{package}\nSystem: {}\nDesktop: {}\nHEIC photos: {}, videos: {}",
        env!("CARGO_PKG_VERSION"),
        system,
        desktop,
        yes(works(Kind::Heic)),
        yes(works(Kind::Video)),
    )
}

/// "Windows 10.0.22631": 22000 and more is what's called Windows 11.
#[cfg(windows)]
fn windows() -> String {
    let at = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = windows_registry::LOCAL_MACHINE
        .open(at)
        .and_then(|k| k.get_string("CurrentBuildNumber"));
    match build {
        Ok(b) if b.bytes().all(|c| c.is_ascii_digit()) => format!("Windows 10.0.{b}"),
        _ => "Windows".into(),
    }
}

#[cfg(not(windows))]
fn windows() -> String {
    String::new()
}

fn system(os_release: &str) -> String {
    os_release
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map_or("unknown", |n| n.trim_matches('"'))
        .to_string()
}

/// The address of a new report, with what went wrong in the user's words.
pub fn link(what: &str, details: &str) -> String {
    let what = what.trim();
    let title: String = what.chars().take(80).collect();
    let body = format!(
        "**What went wrong**\n{what}\n\n**What I did just before**\n\n\n**Details**\n```\n{details}\n```\n"
    );
    url::Url::parse_with_params(
        "https://github.com/sweatshopking/DriveDeck-Photos/issues/new",
        [("title", title.as_str()), ("body", body.as_str())],
    )
    .map(String::from)
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_has_the_system_and_nothing_of_the_user() {
        assert_eq!(system("ID=x\nPRETTY_NAME=\"Fedora 43\"\n"), "Fedora 43");
        let d = details();
        for private in ["HOME", "USER", "USERPROFILE", "USERNAME", "COMPUTERNAME"] {
            if let Ok(v) = std::env::var(private) {
                assert!(!d.contains(&v), "{private}");
            }
        }
        let l = link(" It's & broken ", "a\nb");
        assert!(l.contains("title=It%27s+%26+broken&body="), "{l}");
        assert!(l.contains("%60%60%60%0Aa%0Ab%0A%60%60%60"), "{l}");
    }
}
