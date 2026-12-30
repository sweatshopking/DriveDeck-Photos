// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What this system is missing to show every photo and video, and the one command that adds it.
//! Nothing is guessed from what's installed: a tiny picture of each kind is really opened. The
//! commands were tried on fresh systems (Debian 12 and 13, Ubuntu 22.04 and 24.04, Fedora 43);
//! openSUSE's is the one its users settled on.

use drivedeck_core::tr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::engine::{heif, mpv};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Heic,
    Avif,
    Video,
}

/// What a file needs besides Photos itself.
pub fn kind(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "heic" | "heif" | "hif" => Some(Kind::Heic),
        "avif" => Some(Kind::Avif),
        _ => crate::engine::file_types::is_supported_video(path).then_some(Kind::Video),
    }
}

/// Can this system show them? (Once it can, it isn't asked again; until then it is: whatever was
/// missing may have been installed since.)
pub fn works(kind: Kind) -> bool {
    // (pictures of what it looks like when something is missing)
    if cfg!(feature = "shots") && std::env::var_os("DDP_LACKS").is_some() {
        return false;
    }
    static YES: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
    let known = &YES[kind as usize];
    if known.load(Ordering::Relaxed) {
        return true;
    }
    let now = match kind {
        Kind::Heic => opens(include_bytes!("engine/samples/t.heic")),
        Kind::Avif => opens(include_bytes!("engine/samples/t.avif")),
        Kind::Video => mpv::there(),
    };
    known.store(now, Ordering::Relaxed);
    now
}

fn opens(sample: &[u8]) -> bool {
    use std::io::Write;
    heif::there()
        && tempfile::NamedTempFile::new().is_ok_and(|mut f| {
            f.write_all(sample).is_ok() && heif::decode(f.path()).is_some_and(|i| i.0.width() == 64)
        })
}

/// What to say about it, and the command that fixes it ("" when there's none to give).
pub struct Help {
    pub title: String,
    pub text: String,
    pub command: String,
}

#[cfg(windows)]
pub fn help(kind: Kind) -> Help {
    // (what opens them comes with Photos there: it's only missing when somebody took it away)
    Help {
        title: match kind {
            Kind::Heic => tr!("HEIC photos need one more thing"),
            Kind::Avif => tr!("AVIF photos need one more thing"),
            Kind::Video => tr!("Videos need one more thing"),
        },
        text: tr!(
            "Photos brings along what opens these, but it's missing here. Install Photos again."
        ),
        command: String::new(),
    }
}

#[cfg(not(windows))]
pub fn help(kind: Kind) -> Help {
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let fixed = Path::new("/run/ostree-booted").exists();
    let split = std::process::Command::new("apt-cache")
        .args(["pkgnames", "libheif-plugin-libde265"])
        .output()
        .is_ok_and(|o| !o.stdout.is_empty());
    let command = command(&os, kind, fixed, split);
    let (title, what) = match kind {
        Kind::Heic => (
            tr!("HEIC photos need one more thing"),
            tr!(
                "HEIC is how iPhones save photos. Many Linux systems leave out the part that opens them, because of its licence. It's free to add."
            ),
        ),
        Kind::Avif => (
            tr!("AVIF photos need one more thing"),
            tr!("Your system doesn't have the part that opens these photos yet. It's free to add."),
        ),
        Kind::Video => (
            tr!("Videos need one more thing"),
            tr!("Photos plays videos with mpv, a free player that isn't on your system yet."),
        ),
    };
    let how = match (command.is_empty(), fixed, kind) {
        (true, _, Kind::Video) => {
            tr!("In your system's software app, install mpv. Then open Photos again.")
        }
        (true, ..) => {
            tr!(
                "In your system's software app, install libheif and libde265. Then open Photos again."
            )
        }
        (false, true, _) => {
            tr!(
                "Copy this line, paste it in a terminal and press Enter. Then restart the computer."
            )
        }
        _ => {
            tr!(
                "Copy this line, paste it in a terminal and press Enter. It asks for your password. Then close Photos and open it again."
            )
        }
    };
    Help {
        title,
        text: format!("{what}\n\n{how}"),
        command,
    }
}

/// `fixed`: a system whose own files don't change while it runs (Silverblue, Bazzite).
/// `split`: Debian's libheif comes in parts.
#[cfg(any(not(windows), test))]
#[cfg(any(not(windows), test))]
fn command(os_release: &str, kind: Kind, fixed: bool, split: bool) -> String {
    let of = |key: &str| {
        os_release
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .map(|v| v.trim_matches('"').to_ascii_lowercase())
            .unwrap_or_default()
    };
    let ids = format!("{} {}", of("ID="), of("ID_LIKE="));
    let is = |names: &[&str]| ids.split(' ').any(|i| names.contains(&i));
    let video = kind == Kind::Video;
    // (SteamOS says it's like Arch, but takes nothing from pacman)
    if is(&["steamos"]) {
        return String::new();
    }
    if is(&["arch"]) {
        let what = if video { "mpv" } else { "libheif" };
        return format!("sudo pacman -S --needed {what}");
    }
    if is(&["debian", "ubuntu"]) {
        let what = match (kind, split) {
            (Kind::Video, _) => "mpv",
            (_, true) => "libheif1 libheif-plugin-libde265 libheif-plugin-aomdec",
            _ => "libheif1",
        };
        return format!("sudo apt install {what}");
    }
    if is(&["fedora"]) && !is(&["rhel"]) {
        let get = if fixed { "rpm-ostree" } else { "sudo dnf" };
        let more = "https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-$(rpm -E %fedora).noarch.rpm";
        return match kind {
            Kind::Video => format!("{} install mpv-libs", get),
            Kind::Avif => format!("{} install libheif", get),
            // (its extra packages only count after a restart there: two steps can't be one line)
            Kind::Heic if fixed => String::new(),
            Kind::Heic => format!(
                "{} install {} && {} install libheif-freeworld",
                get, more, get
            ),
        };
    }
    if is(&["opensuse", "suse"]) {
        return match kind {
            Kind::Video => "sudo zypper install mpv".into(),
            Kind::Avif => "sudo zypper install libheif1".into(),
            // (from Packman, which has to be added first, differently for each version)
            Kind::Heic => String::new(),
        };
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_system_gets_its_own_line_or_none() {
        let arch = "NAME=x\nID=cachyos\nID_LIKE=arch\n";
        let ubuntu = "ID=ubuntu\nID_LIKE=debian\n";
        let mint = "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n";
        let fedora = "ID=fedora\n";
        let c = |os, k| command(os, k, false, true);
        assert_eq!(c(arch, Kind::Heic), "sudo pacman -S --needed libheif");
        for os in [ubuntu, mint, "ID=debian\n"] {
            assert!(c(os, Kind::Heic).contains("libheif-plugin-libde265"));
            assert_eq!(
                command(os, Kind::Heic, false, false),
                "sudo apt install libheif1"
            );
            assert_eq!(c(os, Kind::Video), "sudo apt install mpv");
        }
        assert!(c(fedora, Kind::Heic).ends_with("sudo dnf install libheif-freeworld"));
        assert_eq!(command(fedora, Kind::Heic, true, false), "");
        assert_eq!(c("ID=steamos\nID_LIKE=arch\n", Kind::Video), "");
        assert_eq!(c("ID=\"rhel\"\nID_LIKE=\"fedora\"\n", Kind::Heic), "");
        assert_eq!(c("", Kind::Heic), "");
    }

    #[test]
    fn asks_only_where_something_is_needed() {
        let k = |p| kind(Path::new(p));
        assert_eq!(k("a/B.HEIC"), Some(Kind::Heic));
        assert_eq!(k("a.avif"), Some(Kind::Avif));
        assert_eq!(k("a.mp4"), Some(Kind::Video));
        assert_eq!((k("a.jpg"), k("heic")), (None, None));
    }
}
