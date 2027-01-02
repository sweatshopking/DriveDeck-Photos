// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Keeps Photos up to date: once a day it asks GitHub whether there's a newer release (nothing is
//! sent but the question). An AppImage is replaced by itself, for the next time Photos opens; a
//! .deb or .rpm needs a password, so it's offered. Copies from elsewhere (Arch's packages, one
//! built by hand) are left to where they came from. On Windows the installer does it, once Photos is closed.

use drivedeck_core::tr;
use std::fs::File;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use drivedeck_core::core::cache_home;
use sha2::{Digest, Sha256};

const API: &str = "https://api.github.com/repos/sweatshopking/DriveDeck-Photos/releases/latest";
pub const PAGE: &str = "https://github.com/sweatshopking/DriveDeck-Photos/releases/latest";
const ID: &str = "drivedeck-photos";
const NOW: &str = env!("CARGO_PKG_VERSION");
/// How often it asks.
const DAY: Duration = Duration::from_secs(24 * 3600);
/// No release is ever this big.
const MOST: u64 = 600 << 20;

#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// This version is out, and installing it needs a password.
    Out(String),
    /// This version is in place: it's there the next time Photos opens.
    Ready(String),
    /// This version is being installed: Photos has to close for it, and is opened again.
    Closing(String),
    Working,
    /// The password wasn't given.
    Stopped,
    Problem(String),
}

/// How this copy came here.
#[derive(Debug, Clone, PartialEq)]
pub enum Way {
    AppImage(PathBuf),
    /// The end of the file's name, and the command that installs it (its path goes last).
    Package(&'static str, Vec<&'static str>),
    /// Windows' installer, which was used before.
    Installer,
}

fn which(tool: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(tool))
        .find(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && runs(&m)))
}

#[cfg(unix)]
fn runs(m: &std::fs::Metadata) -> bool {
    m.permissions().mode() & 0o111 != 0
}

#[cfg(windows)]
fn runs(_: &std::fs::Metadata) -> bool {
    true
}

/// Who may read, change and start a file. (On Windows its folder says so.)
#[cfg(unix)]
fn allow(p: &Path, mode: u32) -> std::io::Result<()> {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))
}

#[cfg(windows)]
fn allow(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}

/// None: it isn't Photos' to update.
pub fn way() -> Option<Way> {
    if cfg!(windows) {
        let me = std::env::current_exe().ok()?;
        return installed(&me, installed_in().as_deref()).then_some(Way::Installer);
    }
    if let Some(a) = std::env::var_os("APPIMAGE") {
        return Some(Way::AppImage(a.into()));
    }
    let me = std::env::current_exe().ok()?;
    if !me.starts_with("/usr/") || which("pkexec").is_none() {
        return None;
    }
    let owns = |tool: &str, how: &str| {
        which(tool).is_some()
            && Command::new(tool)
                .arg(how)
                .arg(&me)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
    };
    let deb = owns("dpkg", "-S");
    let rpm = !deb && owns("rpm", "-qf");
    package_way(deb, rpm, |t| which(t).is_some())
}

/// Where the installer says that it put Photos, which is where it puts an update, too.
#[cfg(windows)]
fn installed_in() -> Option<PathBuf> {
    const SAID: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\DriveDeckPhotos";
    let key = windows_registry::CURRENT_USER.open(SAID).ok()?;
    key.get_string("InstallLocation").ok().map(PathBuf::from)
}

#[cfg(not(windows))]
fn installed_in() -> Option<PathBuf> {
    None
}

/// Whether this very program is the one that was installed `there`. (Not a copy of it in another folder, whatever else is in that one:
/// most programs for Windows have an "uninstall.exe".)
fn installed(me: &Path, there: Option<&Path>) -> bool {
    let folder = |p: &Path| p.canonicalize().ok();
    there.is_some_and(|there| {
        me.parent()
            .and_then(folder)
            .is_some_and(|f| Some(f) == folder(there))
    })
}

fn package_way(deb: bool, rpm: bool, has: impl Fn(&str) -> bool) -> Option<Way> {
    if deb {
        let how = ["pkexec", "apt-get", "install", "-y"];
        return Some(Way::Package("deb", how.into()));
    }
    if !rpm {
        return None;
    }
    let how: &[&'static str] = if has("dnf") {
        &["pkexec", "dnf", "install", "-y"]
    } else if has("zypper") {
        &[
            "pkexec",
            "zypper",
            "--non-interactive",
            "install",
            "--allow-unsigned-rpm",
        ]
    } else {
        &["pkexec", "rpm", "-U"]
    };
    Some(Way::Package("rpm", how.into()))
}

/// "1.2.3" or "v1.2.3"; anything else (a trial version) is None.
fn parts(v: &str) -> Option<[u64; 3]> {
    let v = v.trim();
    let n: Option<Vec<u64>> = v
        .strip_prefix('v')
        .unwrap_or(v)
        .split('.')
        .map(|n| n.parse().ok())
        .collect();
    n?.try_into().ok()
}

fn newer(a: &str, than: &str) -> bool {
    matches!((parts(a), parts(than)), (Some(a), Some(b)) if a > b)
}

/// A release as GitHub tells it: its version, and each file's name and link.
#[derive(Debug, Clone, PartialEq)]
struct Release {
    version: String,
    files: Vec<(String, String)>,
}

fn read_release(v: &serde_json::Value) -> Option<Release> {
    // (drafts and trials aren't for everyone)
    if ["draft", "prerelease"]
        .iter()
        .any(|k| v[k].as_bool() == Some(true))
    {
        return None;
    }
    let version = parts(v["tag_name"].as_str()?)?.map(|n| n.to_string());
    let files = v["assets"].as_array()?.iter().filter_map(|a| {
        let link = a["browser_download_url"].as_str()?;
        let ours = link.starts_with("https://github.com/sweatshopking/DriveDeck-Photos/");
        ours.then(|| Some((a["name"].as_str()?.to_string(), link.to_string())))?
    });
    Some(Release {
        version: version.join("."),
        files: files.collect(),
    })
}

impl Release {
    fn link(&self, name: &str) -> Option<&str> {
        let f = self.files.iter().find(|(n, _)| n == name)?;
        Some(&f.1)
    }

    /// The file for this way of installing and this kind of PC.
    fn file(&self, way: &Way, arch: &str) -> Option<String> {
        let v = &self.version;
        match way {
            Way::AppImage(_) => Some(format!("DriveDeck-Photos-{v}-{arch}.AppImage")),
            // (an x86_64 one that runs on an ARM PC goes on being one)
            Way::Installer => Some(format!("DriveDeck-Photos-{v}-{arch}-setup.exe")),
            Way::Package("deb", _) => {
                let arch = match arch {
                    "x86_64" => "amd64",
                    "aarch64" => "arm64",
                    _ => return None,
                };
                Some(format!("{ID}_{v}_{arch}.deb"))
            }
            // (its own number after the version can be any)
            Way::Package(..) => {
                let (start, end) = (format!("{ID}-{v}-"), format!(".{arch}.rpm"));
                let mut names = self.files.iter().map(|f| &f.0);
                names
                    .find(|n| n.starts_with(&start) && n.ends_with(&end))
                    .cloned()
            }
        }
    }
}

/// What a list of sums ("<sum>  <name>" on each line) says about a file.
fn sum_of(list: &str, name: &str) -> Option<String> {
    list.lines().find_map(|l| {
        let (sum, n) = l.trim().split_once(char::is_whitespace)?;
        let good = sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit());
        (good && n.trim_start().trim_start_matches('*') == name).then(|| sum.to_lowercase())
    })
}

fn get(link: &str, most: Duration) -> Result<ureq::Body, String> {
    if !crate::settings::online() {
        return Err(tr!("Photos is set to stay offline."));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(most))
        .build()
        .into();
    // (GitHub wants a name; it says nothing about who asks)
    let said = agent.get(link).header("User-Agent", ID).call();
    said.map(|r| r.into_body())
        .map_err(|_| tr!("The download didn't work. Check the connection and try again."))
}

fn latest() -> Result<Option<Release>, String> {
    let text = get(API, Duration::from_secs(20))?
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let v = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(read_release(&v))
}

fn asked_file() -> PathBuf {
    cache_home().join("drivedeck-photos/asked-for-updates")
}

/// It's been a day (or the clock was put back since).
fn due(file: &Path) -> bool {
    let when = std::fs::metadata(file).and_then(|m| m.modified());
    when.map_or(true, |t| t.elapsed().map_or(true, |e| e >= DAY))
}

/// How often getting this version went wrong today.
fn tries(file: &Path, version: &str) -> u32 {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    match text.split_once('\n') {
        Some((v, n)) if v == version => n.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// It broke off: again at the next look, an hour from now. Not after the third time, or one that can't
/// work would be fetched all day long: then it's tomorrow.
fn sooner(file: &Path, version: &str, tried: u32) {
    if tried >= 3 {
        return;
    }
    let written = std::fs::write(file, format!("{version}\n{tried}"));
    let at = std::time::SystemTime::now() - DAY + Duration::from_secs(3000);
    let set = written
        .and_then(|()| File::options().write(true).open(file))
        .and_then(|f| f.set_modified(at));
    if let Err(e) = set {
        crate::note!("when to look for updates again couldn't be kept: {e}");
    }
}

static BUSY: AtomicBool = AtomicBool::new(false);

/// Looks once a day for as long as Photos is open, and says what comes of it. What can't be
/// looked up is nobody's trouble: it's looked up later.
pub fn watch(tell: impl Fn(News) + Send + 'static) {
    std::thread::spawn(move || {
        // (opening comes first)
        std::thread::sleep(Duration::from_secs(20));
        let Some(way) = way() else { return };
        let mut told = String::new();
        let mut first = matches!(way, Way::Package(..) | Way::Installer);
        loop {
            let s = crate::settings::load();
            // (a package that was offered is offered again the next time Photos opens)
            let ask = !s.no_updates && !s.offline && (first || due(&asked_file()));
            first &= !ask;
            if let Some(news) = ask.then(|| look(&way, &told)).flatten() {
                if let News::Out(v) | News::Ready(v) = &news {
                    told.clone_from(v);
                }
                tell(news);
            }
            std::thread::sleep(Duration::from_secs(3600));
        }
    });
}

fn look(way: &Way, told: &str) -> Option<News> {
    let release = latest().ok()??;
    let f = asked_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tried = tries(&f, &release.version);
    let _ = std::fs::write(&f, &release.version);
    if !newer(&release.version, NOW) || release.version == told {
        return None;
    }
    // (a release whose files are still being put there: tomorrow)
    let name = release.file(way, std::env::consts::ARCH)?;
    release.link(&name)?;
    release.link("SHA256SUMS.txt")?;
    match way {
        Way::Package(..) | Way::Installer => Some(News::Out(release.version)),
        Way::AppImage(_) => match install(way, &release) {
            Ok(true) => Some(News::Ready(release.version)),
            // (by itself it doesn't complain either)
            Ok(false) => None,
            Err(e) => {
                crate::note!("updating to {}: {e}", release.version);
                sooner(&f, &release.version, tried + 1);
                None
            }
        },
    }
}

/// "Update": gets and installs what's newest now.
pub fn now(tell: impl Fn(News) + Send + 'static) {
    std::thread::spawn(move || {
        tell(News::Working);
        let done = way()
            .ok_or_else(|| tr!("This copy of Photos is updated by where it came from."))
            .and_then(|way| {
                let release = latest()?.ok_or(tr!("There's no newer version just now."))?;
                if !newer(&release.version, NOW) {
                    return Err(tr!("There's no newer version just now."));
                }
                Ok((install(&way, &release)?, release.version, way))
            });
        tell(match done {
            Ok((true, v, Way::Installer)) => News::Closing(v),
            Ok((true, v, _)) => News::Ready(v),
            Ok((false, ..)) => News::Stopped,
            Err(e) => {
                crate::note!("updating: {e}");
                News::Problem(e)
            }
        });
    });
}

/// False: the password wasn't given.
fn install(way: &Way, release: &Release) -> Result<bool, String> {
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err(tr!("It's being updated already."));
    }
    struct Free;
    impl Drop for Free {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::SeqCst);
        }
    }
    let _free = Free;
    let lacks = || tr!("This version has no file for this PC.");
    let name = release
        .file(way, std::env::consts::ARCH)
        .ok_or_else(lacks)?;
    let link = release.link(&name).ok_or_else(lacks)?;
    let sums = release.link("SHA256SUMS.txt").ok_or_else(lacks)?;
    let sums = get(sums, Duration::from_secs(60))?
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let sum = sum_of(&sums, &name).ok_or_else(lacks)?;
    let body = |_: ()| get(link, Duration::from_secs(3600)).map(|b| b.into_reader());
    match way {
        Way::AppImage(at) => {
            // (the file itself, not a link to it: that stays one)
            let at = at.canonicalize().map_err(|e| e.to_string())?;
            let new = at.with_file_name(format!(".{ID}.{}.new", std::process::id()));
            swap(
                &at,
                &new,
                || keep(body(())?, &new, &sum, 0o755),
                |f| says(f, &release.version),
            )?;
            Ok(true)
        }
        Way::Installer => {
            let dir = cache_home().join("drivedeck-photos/update");
            std::fs::create_dir_all(&dir).map_err(|e| tr!("It couldn't be saved: {}", e))?;
            let file = dir.join(&name);
            keep(body(())?, &file, &sum, 0o644)?;
            // (it asks nothing, waits till Photos is closed, and opens it again: packaging/windows/installer.nsi)
            Command::new(&file)
                .args(["/S", "/UPDATE"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(|_| true)
                .map_err(|_| tr!("The system couldn't install it. The download page has it too."))
        }
        Way::Package(_, how) => {
            let dir = cache_home().join("drivedeck-photos/update");
            let no = |e: std::io::Error| tr!("It couldn't be saved: {}", e);
            std::fs::create_dir_all(&dir).map_err(no)?;
            allow(&dir, 0o700).map_err(no)?;
            let file = dir.join(&name);
            keep(body(())?, &file, &sum, 0o644)?;
            let all = drivedeck_core::package::as_root(how, &file, &sum);
            let done = Command::new(&all[0])
                .args(&all[1..])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = std::fs::remove_file(&file);
            match done.map(|s| s.code()) {
                Ok(Some(0)) => Ok(true),
                // (pkexec: closed, or not allowed)
                Ok(Some(126 | 127)) => Ok(false),
                _ => Err(tr!(
                    "The system couldn't install it. The download page has it too."
                )),
            }
        }
    }
}

/// Saves what comes, only for as long as it's what it should be.
fn keep(from: impl Read, to: &Path, sum: &str, mode: u32) -> Result<(), String> {
    let no = |e: std::io::Error| {
        let _ = std::fs::remove_file(to);
        tr!("It couldn't be saved: {}", e)
    };
    let _ = std::fs::remove_file(to);
    let mut new = std::fs::OpenOptions::new();
    new.write(true).create_new(true);
    #[cfg(unix)]
    new.mode(0o600);
    let mut out = new
        .open(to)
        .map_err(|e| tr!("It couldn't be saved: {}", e))?;
    let mut from = from.take(MOST);
    let mut sums = Sha256::new();
    let mut part = vec![0; 1 << 16];
    loop {
        let n = from.read(&mut part).map_err(no)?;
        if n == 0 {
            break;
        }
        sums.update(&part[..n]);
        std::io::Write::write_all(&mut out, &part[..n]).map_err(no)?;
    }
    let got: String = sums.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != sum {
        let _ = std::fs::remove_file(to);
        return Err(tr!(
            "What was downloaded isn't what it should be, so it wasn't used."
        ));
    }
    out.sync_all().map_err(no)?;
    allow(to, mode).map_err(no)
}

/// Puts a new file in the place of one, in one step, once it has been tried: whatever goes wrong,
/// there's always one that works.
fn swap(
    at: &Path,
    new: &Path,
    make: impl FnOnce() -> Result<(), String>,
    works: impl FnOnce(&Path) -> bool,
) -> Result<(), String> {
    make()?;
    let done = if works(new) {
        std::fs::rename(new, at).map_err(|e| tr!("It couldn't be saved: {}", e))
    } else {
        Err(tr!(
            "The new version doesn't start on this PC, so this one stays."
        ))
    };
    if done.is_err() {
        let _ = std::fs::remove_file(new);
    }
    done
}

/// Whether a program starts and says it's this version.
fn says(program: &Path, version: &str) -> bool {
    let started = Command::new(program)
        .arg("--version")
        // (without the ones of the AppImage that runs now)
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .env_remove("LD_LIBRARY_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = started else { return false };
    for _ in 0..150 {
        if let Ok(Some(s)) = child.try_wait() {
            let mut said = String::new();
            let out = child.stdout.take();
            let _ = out.map(|mut o| o.read_to_string(&mut said));
            return s.success() && said.split_whitespace().last() == Some(version);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Release {
        let file = |n: &str| {
            serde_json::json!({"name": n, "browser_download_url":
                format!("https://github.com/sweatshopking/DriveDeck-Photos/releases/download/v1.2.0/{n}")})
        };
        let v = serde_json::json!({"tag_name": "v1.2.0", "draft": false, "prerelease": false, "assets": [
            file("drivedeck-photos-1.2.0-3.x86_64.rpm"), file("drivedeck-photos_1.2.0_amd64.deb"),
            file("DriveDeck-Photos-1.2.0-x86_64.AppImage"), file("SHA256SUMS.txt"),
            file("DriveDeck-Photos-1.2.0-x86_64-setup.exe"),
            {"name": "elsewhere.deb", "browser_download_url": "https://example.com/elsewhere.deb"},
        ]});
        read_release(&v).unwrap()
    }

    #[test]
    fn the_right_file_for_each_way() {
        let r = release();
        assert_eq!(r.version, "1.2.0");
        assert_eq!(r.files.len(), 5, "only from Photos' own page");
        let deb = package_way(true, false, |_| false).unwrap();
        let rpm = package_way(false, true, |t| t == "zypper").unwrap();
        let app = Way::AppImage("/x".into());
        let has = |w: &Way| r.link(&r.file(w, "x86_64").unwrap()).is_some();
        assert!(has(&deb) && has(&rpm) && has(&app) && has(&Way::Installer));
        assert!(
            r.link(&r.file(&Way::Installer, "aarch64").unwrap())
                .is_none()
        );
        assert!(matches!(&rpm, Way::Package("rpm", how) if how[1] == "zypper"));
        assert_eq!(r.file(&rpm, "aarch64"), None);
        assert!(r.link(&r.file(&deb, "aarch64").unwrap()).is_none());
        assert_eq!(package_way(false, false, |_| true), None);
    }

    #[test]
    fn only_the_installed_one_is_updated_by_the_installer() {
        let d = tempfile::tempdir().unwrap();
        let (ours, copy) = (d.path().join("DriveDeck Photos"), d.path().join("Tools"));
        for f in [&ours, &copy] {
            std::fs::create_dir(f).unwrap();
            std::fs::write(f.join("drivedeck-photos.exe"), "x").unwrap();
            std::fs::write(f.join("uninstall.exe"), "x").unwrap();
        }
        let (me, other) = (
            ours.join("drivedeck-photos.exe"),
            copy.join("drivedeck-photos.exe"),
        );
        assert!(installed(&me, Some(&ours)));
        assert!(
            !installed(&other, Some(&ours)),
            "another program's uninstall.exe"
        );
        assert!(!installed(&me, None), "never installed");
        assert!(!installed(&me, Some(&d.path().join("gone"))));
    }

    #[test]
    fn versions_and_trials() {
        assert!(newer("v0.2.0", "0.1.9") && newer("1.10.0", "1.9.9"));
        assert!(
            !newer("0.1.0", "0.1.0") && !newer("0.2.0-beta", "0.1.0") && !newer("0.2", "0.1.0")
        );
        let v = |k: &str| serde_json::json!({"tag_name": "v9.0.0", k: true, "assets": []});
        assert!(read_release(&v("draft")).is_none() && read_release(&v("prerelease")).is_none());
        assert!(read_release(&v("x")).is_some());
        assert!(read_release(&serde_json::json!({"message": "Not Found"})).is_none());
    }

    #[test]
    fn asked_once_a_day() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("asked");
        assert!(due(&f));
        std::fs::write(&f, "").unwrap();
        assert!(!due(&f));
        let set = |t| crate::storage::files::set_date(&f, t).unwrap();
        let now = std::time::SystemTime::now();
        set(now - DAY - Duration::from_secs(5));
        assert!(due(&f));
        set(now + DAY);
        assert!(due(&f), "the clock was wrong then");
    }

    #[test]
    fn one_that_broke_off_is_tried_again_in_an_hour() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("asked");
        let later = |by: Duration| {
            let was = std::fs::metadata(&f).unwrap().modified().unwrap();
            let f = File::options().write(true).open(&f).unwrap();
            f.set_modified(was - by).unwrap();
        };
        assert_eq!(tries(&f, "1.2.0"), 0);
        std::fs::write(&f, "1.2.0").unwrap();
        assert_eq!(tries(&f, "1.2.0"), 0);
        sooner(&f, "1.2.0", 1);
        assert!(!due(&f), "not at once, if Photos is opened again");
        assert_eq!(tries(&f, "1.2.0"), 1);
        assert_eq!(tries(&f, "1.3.0"), 0, "another version has its own three");
        later(Duration::from_secs(3600));
        assert!(due(&f));
        std::fs::write(&f, "1.2.0").unwrap();
        sooner(&f, "1.2.0", 3);
        later(Duration::from_secs(3600));
        assert!(!due(&f), "three times is enough for a day");
        assert_eq!(tries(&f, "1.2.0"), 0, "tomorrow it's three again");
    }

    // (its programs are shell scripts)
    #[cfg(unix)]
    #[test]
    fn only_what_is_right_and_works_takes_its_place() {
        let d = tempfile::tempdir().unwrap();
        let (at, new) = (d.path().join("Photos.AppImage"), d.path().join(".new"));
        let program = |v: &str| format!("#!/bin/sh\necho \"DriveDeck Photos {v}\"\n");
        std::fs::write(&at, program("1.0.0")).unwrap();
        let sum = |t: &str| -> String {
            let s = Sha256::digest(t.as_bytes());
            s.iter().map(|b| format!("{b:02x}")).collect()
        };
        let good = program("1.2.0");
        let list = format!("{}  other\n{} *it\nshort it\n", "0".repeat(64), sum(&good));
        assert_eq!(sum_of(&list, "it"), Some(sum(&good)));
        assert_eq!(sum_of(&list, "none"), None);
        let go = |text: &str, sum: &str| {
            swap(
                &at,
                &new,
                || keep(text.as_bytes(), &new, sum, 0o755),
                |f| says(f, "1.2.0"),
            )
        };
        let there = || std::fs::read_to_string(&at).unwrap();

        // cut short; another version; one that doesn't start: the old one stays, and nothing's left
        assert!(go(&good[..20], &sum(&good)).is_err());
        let (other, bad) = (program("1.1.0"), "not a program".to_string());
        assert!(go(&other, &sum(&other)).is_err() && go(&bad, &sum(&bad)).is_err());
        assert_eq!(there(), program("1.0.0"));
        assert!(!new.exists());

        go(&good, &sum(&good)).unwrap();
        assert_eq!(there(), good);
        let mode = std::fs::metadata(&at).unwrap().permissions().mode();
        assert!(mode & 0o111 == 0o111 && !new.exists());
    }
}
