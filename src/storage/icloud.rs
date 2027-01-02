// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Photos from iCloud. Apple has no official way in, so a free program, icloudpd, copies them into a
//! folder on this computer, and Photos shows that folder. While Photos is open it runs now and then
//! for what's new. It only ever fetches: none of its options that delete anything are used.
//!
//! The password is typed into icloudpd's own page, which only this computer can open, and isn't kept
//! by it or by Photos. When Apple wants it again, nothing is tried until the person signs in: many
//! tries in a row can lock an account.

use drivedeck_core::tr;
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::engine::fetch;

mod took;
pub use took::begin;

/// What stands for it among the accounts in Options.
pub const ID: &str = "icloud:";
pub const ABOUT: &str = "https://github.com/icloud-photos-downloader/icloud_photos_downloader";
/// The oldest one that keeps its page on this computer, says how it's going, and doesn't try a
/// refused password again.
const OLDEST: [u64; 3] = [1, 37, 1];
const HOUR: u64 = 60 * 60;
/// So much stays free on the drive.
const SPARE: u64 = 2 << 30;
/// So many in a row that are here already: nothing older is new.
const KNOWN: &str = "200";

/// The program as its makers give it out, for this kind of computer.
pub fn offered() -> Option<fetch::File> {
    macro_rules! file {
        ($which:literal, $size:literal, $sum:literal) => {
            fetch::File {
                name: concat!("icloudpd-1.37.1-", $which),
                link: concat!(
                    "https://github.com/icloud-photos-downloader/icloud_photos_downloader/releases/download/v1.37.1/icloudpd-1.37.1-",
                    $which
                ),
                sum: $sum,
                size: $size,
            }
        };
    }
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(file!(
            "linux-amd64",
            39496648,
            "6b3b16ef3a0492d3c74ce0e91282e9af4ae4749cbf274c039755a57a327de7a7"
        )),
        ("linux", "aarch64") => Some(file!(
            "linux-arm64",
            38643760,
            "8b04226868422f354f9dfcad3b34428ebcd4bdf361577a0e8a6a4985992140a7"
        )),
        // (the only one for Windows; on PCs with an ARM processor Windows runs it too)
        ("windows", _) => Some(file!(
            "windows-amd64.exe",
            22272820,
            "79ee55cf4e26a5690aea2469c845ffc5309583e08a182dcf67b88a06df699ee4"
        )),
        _ => None,
    }
}

fn programs() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/programs")
}

/// Fetches the program. `far`: how far it is, 0 to 1; it says whether to go on.
pub fn get_program(far: &mut dyn FnMut(f32) -> bool) -> Result<(), String> {
    let Some(f) = offered() else {
        return Err(tr!("There's no icloudpd for this kind of computer."));
    };
    let dir = programs();
    fetch::fetch(&dir, &[&f], "iCloud", far)?;
    let it = dir.join(f.name);
    if it.exists() {
        may_run(&it).map_err(|e| tr!("The files couldn't be saved: {}", e))?;
    }
    Ok(())
}

fn may_run(it: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(it, std::fs::Permissions::from_mode(0o700))?;
    }
    let _ = it;
    Ok(())
}

/// (on Windows without the black window that programs for the command line get)
fn quiet(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    c
}

/// "version:1.37.1, commit sha:…"
fn version(said: &str) -> Option<[u64; 3]> {
    let v = said.trim().strip_prefix("version:")?.split(',').next()?;
    let parts: Option<Vec<u64>> = v.trim().split('.').map(|n| n.parse().ok()).collect();
    parts?.try_into().ok()
}

/// The program, if there's one that's new enough: the system's own first, for it may be newer.
pub fn program() -> Option<PathBuf> {
    static FOUND: Mutex<Option<PathBuf>> = Mutex::new(None);
    let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = found.as_ref().filter(|p| p.exists()) {
        return Some(p.clone());
    }
    let own = offered().filter(|f| fetch::has(&programs(), f));
    let own = own.map(|f| programs().join(f.name));
    let name = format!("icloudpd{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut all: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(&name))
        .collect();
    if let Some(home) = std::env::home_dir() {
        all.push(home.join(".local/bin").join(&name));
    }
    all.extend(own);
    *found = all.into_iter().find(|p| {
        p.is_file()
            && quiet(p)
                .arg("--version")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .is_ok_and(|o| {
                    version(&String::from_utf8_lossy(&o.stdout)).is_some_and(|v| v >= OLDEST)
                })
    });
    found.clone()
}

// ---- what's known about it ----

/// Why the last check didn't work.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Trouble {
    #[default]
    None,
    /// The account's data can't be seen on the web (Advanced Data Protection, or it's turned off).
    Closed,
    /// The drive is nearly full.
    Full,
    /// The program is gone.
    Program,
    /// The folder the photos go to is gone, or its drive.
    Folder,
    /// Some can't be put in that folder; the others were.
    Left,
    Other,
}

const TROUBLES: [(Trouble, &str); 7] = [
    (Trouble::None, ""),
    (Trouble::Closed, "closed"),
    (Trouble::Full, "full"),
    (Trouble::Program, "program"),
    (Trouble::Folder, "folder"),
    (Trouble::Left, "left"),
    (Trouble::Other, "other"),
];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Known {
    pub who: String,
    pub folder: PathBuf,
    /// When everything was last looked through, and when only for what's new.
    pub all: u64,
    pub last: u64,
    /// When it was last tried, and how often in a row that didn't work.
    pub tried: u64,
    pub fails: u32,
    /// Apple wants the password or a code: nothing is tried until then.
    pub asks: bool,
    pub paused: bool,
    /// The way in for accounts with Advanced Data Protection: it sends a question to an Apple device.
    pub consent: bool,
    pub trouble: Trouble,
}

impl Known {
    /// Is something wrong that a click may put right?
    pub fn can_be_tried(&self) -> bool {
        let others = [Trouble::None, Trouble::Left, Trouble::Folder];
        !self.paused && !others.contains(&self.trouble)
    }
}

fn home() -> PathBuf {
    drivedeck_core::core::config_home().join("drivedeck-photos/icloud")
}

/// The sign-in that icloudpd keeps (no password).
pub fn session() -> std::io::Result<PathBuf> {
    let dir = home().join("session");
    drivedeck_core::core::create_private_dir(&dir)?;
    Ok(dir)
}

fn read(text: &str) -> Option<Known> {
    let v: Value = serde_json::from_str(text).ok()?;
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    let is = |k: &str| v[k].as_bool().unwrap_or(false);
    let trouble = v["trouble"].as_str().unwrap_or("");
    Some(Known {
        who: v["who"].as_str().filter(|w| is_who(w))?.into(),
        folder: v["folder"].as_str().filter(|f| !f.is_empty())?.into(),
        all: n("all"),
        last: n("last"),
        tried: n("tried"),
        fails: n("fails").min(99) as u32,
        asks: is("asks"),
        paused: is("paused"),
        consent: is("consent"),
        trouble: TROUBLES
            .iter()
            .find(|t| t.1 == trouble)
            .map_or(Trouble::Other, |t| t.0),
    })
}

fn written(k: &Known) -> String {
    let trouble = TROUBLES
        .iter()
        .find(|t| t.0 == k.trouble)
        .map_or("", |t| t.1);
    json!({
        "who": k.who, "folder": k.folder.to_string_lossy(), "all": k.all, "last": k.last,
        "tried": k.tried, "fails": k.fails, "asks": k.asks, "paused": k.paused,
        "consent": k.consent, "trouble": trouble,
    })
    .to_string()
}

static FILE: Mutex<()> = Mutex::new(());

pub fn known() -> Option<Known> {
    read(&std::fs::read_to_string(home().join("about.json")).ok()?)
}

pub fn keep(k: &Known) -> std::io::Result<()> {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    drivedeck_core::core::create_private_dir(&home())?;
    drivedeck_core::core::atomic_write(&home().join("about.json"), written(k).as_bytes())
}

/// Changes what's known, if it's still there: one that was disconnected meanwhile stays gone.
pub fn change(how: impl FnOnce(&mut Known)) {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut k) = known() {
        how(&mut k);
        let file = home().join("about.json");
        if let Err(e) = drivedeck_core::core::atomic_write(&file, written(&k).as_bytes()) {
            crate::note!("iCloud: its state couldn't be kept: {e}");
        }
    }
}

static SIGNS_IN: AtomicU64 = AtomicU64::new(0);

/// A sign-in begins, by its number: what an older one leaves behind is this one's now.
pub fn signs_in(which: u64) {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    SIGNS_IN.store(which, Ordering::Release);
}

/// A sign-in was called off: nothing of it stays, unless there's a newer one, or it's connected.
pub fn called_off(which: u64) {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if SIGNS_IN.load(Ordering::Acquire) == which && known().is_none() {
        let _ = std::fs::remove_dir_all(home());
    }
}

/// Disconnects it: the sign-in goes, what was copied stays.
pub fn forget() -> std::io::Result<()> {
    stop();
    // (a check that's going on brings what it has when it stops)
    if let Some(k) = known().filter(|_| busy().is_none()) {
        bring_rest(&k);
    }
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    match std::fs::remove_dir_all(home()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// An Apple Account: an email address, or a phone number.
pub fn is_who(w: &str) -> bool {
    let plain = !w.starts_with('-') && !w.contains(|c: char| c.is_whitespace() || c.is_control());
    let number = w.strip_prefix('+').unwrap_or(w);
    let mail = |(a, b): (&str, &str)| !a.is_empty() && b.contains('.') && !b.ends_with('.');
    plain
        && (w.split_once('@').is_some_and(mail)
            || number.len() >= 7 && number.bytes().all(|b| b.is_ascii_digit()))
}

/// What's free on the drive a folder is on, or will be.
pub fn free(folder: &Path) -> Option<u64> {
    let there = folder.ancestors().find(|p| p.exists())?;
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(there.as_os_str().as_bytes()).ok()?;
        // SAFETY: a plain struct for the call to fill in, and a path that ends in 0.
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return None;
        }
        #[allow(clippy::unnecessary_cast)]
        return Some(s.f_bavail as u64 * s.f_frsize as u64);
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let name: Vec<u16> = there.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0;
        // SAFETY: a path that ends in 0, and a number to fill in; the others may be left out
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                name.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }
}

// ---- a run of the program ----

/// How a run is going, as it says itself.
#[derive(Debug, Clone, PartialEq)]
pub enum Now {
    /// Nothing heard yet.
    Quiet,
    /// It wants the password, or the code Apple sent.
    Asks,
    /// What was typed is being looked at.
    Checks,
    /// So many copied by this run.
    Copies(u64),
}

pub struct Run {
    child: Child,
    #[cfg(windows)]
    job: Option<job::Job>,
    /// Where it unpacks itself: gone with it, for it's stopped too suddenly there to clear up.
    #[cfg(windows)]
    unpacked: PathBuf,
    address: String,
    said: Arc<Mutex<Vec<u8>>>,
}

/// An address only this computer has. (The port is always 8080, which others use too: Nextcloud, for
/// one. So the address is one of its own.)
fn an_address() -> String {
    use std::hash::{BuildHasher, Hasher};
    let r = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
        .to_le_bytes();
    let n = |b: u8| b % 253 + 1;
    format!("127.{}.{}.{}", n(r[0]), n(r[1]), n(r[2]))
}

fn arguments(
    address: &str,
    k: &Known,
    to: &Path,
    session: &Path,
    only_sign_in: bool,
    all: bool,
) -> Vec<String> {
    let mut a: Vec<String> = [
        "--webui-host",
        address,
        "--webui-api",
        "--password-provider",
        "webui",
        "--mfa-provider",
        "webui",
        "--no-progress-bar",
        "--log-level",
        "error",
        "--folder-structure",
        "{:%Y/%m}",
        "--keep-unicode-in-filenames",
    ]
    .map(String::from)
    .into();
    a.extend(["--directory".into(), to.to_string_lossy().into_owned()]);
    a.extend([
        "--cookie-directory".into(),
        session.to_string_lossy().into_owned(),
    ]);
    if k.consent {
        a.push("--adp-web-access".into());
    }
    if only_sign_in {
        a.push("--auth-only".into());
    } else if !all {
        a.extend(["--until-found".into(), KNOWN.into()]);
    }
    a.extend(["--username".into(), k.who.clone()]);
    a
}

/// Keeps what a program says, its last words only.
fn hears(mut out: impl Read + Send + 'static, said: Arc<Mutex<Vec<u8>>>) {
    std::thread::spawn(move || {
        let mut part = [0; 4096];
        while let Ok(n @ 1..) = out.read(&mut part) {
            let mut s = said.lock().unwrap_or_else(|e| e.into_inner());
            s.extend_from_slice(&part[..n]);
            let over = s.len().saturating_sub(16 << 10);
            s.drain(..over);
        }
    });
}

impl Run {
    pub fn start(program: &Path, k: &Known, only_sign_in: bool, all: bool) -> std::io::Result<Run> {
        let address = an_address();
        // (signing in copies nothing, and the folder may not be there yet)
        let to = match only_sign_in {
            true => session()?,
            false => took::folder(&k.folder)?,
        };
        drivedeck_core::core::create_private_dir(&to)?;
        let args = arguments(&address, k, &to, &session()?, only_sign_in, all);
        Self::with(program, &args, format!("{address}:8080"), took::zone(&to))
    }

    fn with(
        program: &Path,
        args: &[String],
        address: String,
        zone: Option<String>,
    ) -> std::io::Result<Run> {
        let mut c = quiet(program);
        if let Some(z) = zone {
            c.env("TZ", z);
        }
        c.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // (it starts more programs of its own: they're stopped together)
            c.process_group(0);
            // SAFETY: only a system call between the fork and the program.
            #[cfg(target_os = "linux")]
            unsafe {
                // (it ends when Photos does, however that ends)
                c.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        let unpacked = {
            static N: AtomicU64 = AtomicU64::new(0);
            let all = drivedeck_core::core::cache_home().join("drivedeck-photos/icloudpd");
            // (what was left when the computer went off)
            clear_old(&all);
            let n = N.fetch_add(1, Ordering::AcqRel);
            let it = all.join(format!("{}-{n}", std::process::id()));
            std::fs::create_dir_all(&it)?;
            c.env("TMP", &it).env("TEMP", &it);
            it
        };
        let mut child = c.spawn()?;
        #[cfg(windows)]
        let job = job::Job::with(&child);
        let said = Arc::new(Mutex::new(Vec::new()));
        // (its log goes to the one, and what ends it suddenly to the other)
        if let Some(out) = child.stdout.take() {
            hears(out, said.clone());
        }
        if let Some(out) = child.stderr.take() {
            hears(out, said.clone());
        }
        Ok(Run {
            child,
            #[cfg(windows)]
            job,
            #[cfg(windows)]
            unpacked,
            address,
            said,
        })
    }

    pub fn page(&self) -> String {
        format!("http://{}/", self.address)
    }

    pub fn now(&self) -> Now {
        // (never through a proxy: it's this computer)
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(3)))
            .build()
            .into();
        let said = agent.get(format!("{}api/status", self.page())).call();
        let text = said.ok().and_then(|r| r.into_body().read_to_string().ok());
        text.map_or(Now::Quiet, |t| how(&t))
    }

    /// How it ended, if it did.
    pub fn ended(&mut self) -> Option<Result<(), Trouble>> {
        let ok = match self.child.try_wait() {
            Ok(None) => return None,
            Ok(Some(s)) => s.success(),
            Err(_) => false,
        };
        // (its last words may still be on their way)
        std::thread::sleep(Duration::from_millis(100));
        let said = self.said.lock().unwrap_or_else(|e| e.into_inner());
        let said = String::from_utf8_lossy(&said);
        Some(if ok { Ok(()) } else { Err(trouble(&said)) })
    }

    fn signal(&self, hard: bool) {
        // (there's no asking here: whatever it started ends with it, at once)
        #[cfg(windows)]
        if let Some(j) = &self.job {
            j.end();
        }
        #[cfg(unix)]
        // SAFETY: the group was made for this child, which hasn't been waited for yet.
        unsafe {
            let s = if hard { libc::SIGKILL } else { libc::SIGTERM };
            libc::kill(-(self.child.id() as i32), s);
        }
        let _ = hard;
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.end();
        #[cfg(windows)]
        {
            if let Some(j) = &self.job {
                j.end();
            }
            // (Windows lets go of a program's files a moment after it)
            for _ in 0..20 {
                if std::fs::remove_dir_all(&self.unpacked).is_ok() || !self.unpacked.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// Folders of runs that nobody cleared up, two days old or more.
#[cfg(windows)]
fn clear_old(all: &Path) {
    for e in std::fs::read_dir(all).into_iter().flatten().flatten() {
        let age = e.metadata().and_then(|m| m.modified()).ok();
        let age = age.and_then(|m| m.elapsed().ok()).unwrap_or_default();
        if age > Duration::from_secs(48 * HOUR) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// A program and all it starts, which end together: when they're told to, and when Photos ends, however that is.
#[cfg(windows)]
mod job {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    pub struct Job(OwnedHandle);

    impl Job {
        pub fn with(child: &std::process::Child) -> Option<Job> {
            // SAFETY: documented calls; the new handle is checked and has one owner, and the child's is open as long as it is
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return None;
                }
                let job = Job(OwnedHandle::from_raw_handle(h));
                let mut how: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                how.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let long = size_of_val(&how) as u32;
                let ok = SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    (&raw const how).cast(),
                    long,
                ) != 0
                    && AssignProcessToJobObject(h, child.as_raw_handle()) != 0;
                ok.then_some(job)
            }
        }

        pub fn end(&self) {
            // SAFETY: the handle is open as long as this is there
            unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
        }
    }
}

impl Run {
    fn end(&mut self) {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return;
        }
        self.signal(false);
        let from = Instant::now();
        while matches!(self.child.try_wait(), Ok(None)) {
            if from.elapsed() > Duration::from_secs(3) {
                self.signal(true);
                let _ = self.child.kill();
                let _ = self.child.wait();
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn how(status: &str) -> Now {
    let Ok(v) = serde_json::from_str::<Value>(status) else {
        return Now::Quiet;
    };
    match v["state"].as_str() {
        Some("need_password" | "need_mfa") => Now::Asks,
        Some(s) if s.contains("password") || s.contains("mfa") => Now::Checks,
        Some(_) => Now::Copies(v["downloaded_total"].as_u64().unwrap_or(0)),
        None => Now::Quiet,
    }
}

fn trouble(said: &str) -> Trouble {
    if said.contains("ACCESS_DENIED") || said.contains("Advanced Data Protection") {
        Trouble::Closed
    } else if said.contains("No space left") {
        Trouble::Full
    } else {
        Trouble::Other
    }
}

// ---- now and then ----

static WAKE: AtomicBool = AtomicBool::new(false);
static STOP: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
static GOT: AtomicU64 = AtomicU64::new(0);

/// Looks as soon as it may.
pub fn wake() {
    WAKE.store(true, Ordering::Release);
}

/// Stops a check that's going on.
pub fn stop() {
    STOP.fetch_add(1, Ordering::AcqRel);
}

/// A check is going on: how many it has copied.
pub fn busy() -> Option<u64> {
    BUSY.load(Ordering::Acquire)
        .then(|| GOT.load(Ordering::Acquire))
}

fn time() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Is it time? Every hour; after a check that didn't work it waits longer each time, up to a day.
fn due(k: &Known, now: u64) -> bool {
    if k.asks || k.paused {
        return false;
    }
    // (a clock that was wrong: not in the future)
    let since = |t: u64| if t > now { u64::MAX } else { now - t };
    if k.fails > 0 {
        return since(k.tried) >= HOUR * (1 << k.fails.min(5)).min(24);
    }
    since(k.last) >= HOUR
}

/// Everything is looked through once a day: what was added late, or missed.
fn everything(k: &Known, now: u64) -> bool {
    k.all == 0 || k.all > now || now - k.all >= 24 * HOUR
}

fn may() -> bool {
    crate::settings::online() && !crate::glance::metered()
}

/// Looks for new photos now and then, for as long as Photos is open. `tell`: something about it is
/// different.
pub fn watch(tell: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        if let Some(k) = known() {
            bring_rest(&k);
        }
        loop {
            let asked = WAKE.swap(false, Ordering::AcqRel);
            if let Some(k) = known()
                && (due(&k, time()) || asked && !k.asks && !k.paused)
                && may()
            {
                check(k, &tell);
            }
            for _ in 0..60 {
                if WAKE.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    });
}

/// How one check ended. None: it was stopped, which says nothing about it.
fn check(k: Known, tell: &impl Fn()) {
    let stops = STOP.load(Ordering::Acquire);
    let all = everything(&k, time());
    GOT.store(0, Ordering::Release);
    BUSY.store(true, Ordering::Release);
    tell();
    let end = one_check(&k, all, tell, &|| {
        STOP.load(Ordering::Acquire) != stops || !may()
    });
    BUSY.store(false, Ordering::Release);
    let now = time();
    if STOP.load(Ordering::Acquire) == stops {
        match end {
            Some(end) => change(|k| ended(k, end, all, now)),
            None => crate::note!("iCloud: stopped for now"),
        }
    }
    tell();
}

enum End {
    Done,
    /// It went well, but some can never be put in the folder.
    Left,
    Asks,
    Failed(Trouble),
}

fn ended(k: &mut Known, end: End, all: bool, now: u64) {
    k.tried = now;
    match end {
        End::Done | End::Left => {
            let left = matches!(end, End::Left);
            k.last = now;
            if all {
                k.all = now;
            }
            k.fails = 0;
            k.trouble = if left { Trouble::Left } else { Trouble::None };
        }
        End::Asks => k.asks = true,
        End::Failed(t) => {
            k.fails = (k.fails + 1).min(99);
            k.trouble = t;
            crate::note!("iCloud: a check didn't work ({t:?})");
        }
    }
}

/// What was copied whole when Photos closed, or a check was stopped.
fn bring_rest(k: &Known) {
    let Ok(from) = took::folder(&k.folder) else {
        return;
    };
    if let Err(e) = took::Bringing::default().bring(&from, &k.folder, true) {
        crate::note!(
            "iCloud: what was copied couldn't be put in its folder: {}",
            e.kind()
        );
    }
}

fn one_check(k: &Known, all: bool, tell: &impl Fn(), off: &dyn Fn() -> bool) -> Option<End> {
    // (never made anew here: its drive may only be away, and what goes beside it would be lost to sight)
    let Ok(from) = took::folder(&k.folder) else {
        return Some(End::Failed(Trouble::Folder));
    };
    if took::is_away(&from, &k.folder) {
        return Some(End::Failed(Trouble::Folder));
    }
    bring_rest(k);
    let full = || {
        [&k.folder, &from]
            .iter()
            .any(|d| free(d).is_some_and(|f| f < SPARE))
    };
    if full() {
        return Some(End::Failed(Trouble::Full));
    }
    let Some(program) = program() else {
        return Some(End::Failed(Trouble::Program));
    };
    match Run::start(&program, k, false, all) {
        Ok(run) => {
            let mut bringing = took::Bringing::default();
            let mut bring = |ended: bool| bringing.bring(&from, &k.folder, ended);
            let end = follow(run, tell, off, &full, &mut bring);
            // (also after one that didn't work, or was stopped: what came is whole)
            match (bring(true), end) {
                (Err(e), Some(End::Done)) => {
                    crate::note!(
                        "iCloud: what was copied couldn't be put in its folder: {}",
                        e.kind()
                    );
                    Some(End::Failed(Trouble::Other))
                }
                // (the others came)
                (Ok(()), Some(End::Done)) if took::some_never(&from) => Some(End::Left),
                (_, end) => end,
            }
        }
        Err(e) => {
            crate::note!("iCloud: {}", crate::log::own(e));
            Some(End::Failed(Trouble::Other))
        }
    }
}

fn follow(
    mut run: Run,
    tell: &impl Fn(),
    off: &dyn Fn() -> bool,
    full: &dyn Fn() -> bool,
    bring: &mut dyn FnMut(bool) -> std::io::Result<()>,
) -> Option<End> {
    let mut turns = 0u32;
    loop {
        if let Some(end) = run.ended() {
            return Some(end.map_or_else(End::Failed, |()| End::Done));
        }
        if off() {
            return None;
        }
        if turns.is_multiple_of(4) {
            match run.now() {
                // (nobody is there to type: it isn't tried again until somebody is)
                Now::Asks => return Some(End::Asks),
                Now::Copies(n) if GOT.swap(n, Ordering::AcqRel) != n => tell(),
                _ => {}
            }
            if full() {
                return Some(End::Failed(Trouble::Full));
            }
        }
        turns += 1;
        // (twice a minute: with many photos a look takes a moment)
        if turns.is_multiple_of(60) && GOT.load(Ordering::Acquire) > 0 {
            let _ = bring(false);
            tell();
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// What Options says about it.
pub fn state(k: &Known) -> String {
    if k.asks {
        return tr!("It has to be signed in to again");
    }
    if k.paused {
        return tr!("Not looking for new photos");
    }
    match busy() {
        Some(0) => return tr!("Looking for new photos…"),
        Some(n) => return tr!("Copying photos: {} so far", n),
        None => {}
    }
    match k.trouble {
        Trouble::None => {}
        Trouble::Closed => return tr!("Apple doesn't let it in"),
        Trouble::Full => return tr!("Stopped: this drive is nearly full"),
        Trouble::Program => return tr!("The program icloudpd is gone"),
        Trouble::Folder => return tr!("The drive with that folder isn't connected."),
        Trouble::Left => {
            return tr!("Some couldn't be put in that folder: they may be too large for its drive");
        }
        Trouble::Other => return tr!("The last check didn't work. It's tried again later"),
    }
    if !crate::settings::online() {
        return tr!("Waits while Photos stays offline");
    }
    if k.last == 0 {
        return tr!("Looks for photos soon");
    }
    match time().saturating_sub(k.last) / 60 {
        0..2 => tr!("Checked just now"),
        m @ 2..60 => tr!("Checked {} minutes ago", m),
        _ => tr!("Looks for new photos every hour while Photos is open"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one() -> Known {
        Known {
            who: "me@example.com".into(),
            folder: "/x/iCloud Photos".into(),
            ..Known::default()
        }
    }

    #[test]
    fn knows_whats_an_apple_account() {
        for w in ["me@example.com", "+61400000000", "0400000000"] {
            assert!(is_who(w), "{w}");
        }
        for w in [
            "",
            "me",
            "me@",
            "@example.com",
            "--delete@example.com",
            "a b@example.com",
            "123",
        ] {
            assert!(!is_who(w), "{w}");
        }
    }

    #[test]
    fn whats_known_comes_back_as_it_was() {
        for (trouble, _) in TROUBLES {
            let k = Known {
                all: 5,
                last: 7,
                tried: 8,
                fails: 2,
                asks: true,
                paused: true,
                consent: true,
                trouble,
                ..one()
            };
            assert_eq!(read(&written(&k)), Some(k));
        }
        assert_eq!(read("{}"), None);
        assert_eq!(read(r#"{"who":"--x@a.b","folder":"/x"}"#), None);
    }

    #[test]
    fn nothing_is_tried_while_apple_asks_and_less_and_less_when_it_fails() {
        let now = 1_000 * HOUR;
        let mut k = one();
        assert!(due(&k, now) && everything(&k, now));
        ended(&mut k, End::Done, true, now);
        assert!(!due(&k, now + HOUR - 1) && due(&k, now + HOUR));
        assert!(!everything(&k, now + 23 * HOUR) && everything(&k, now + 24 * HOUR));
        ended(&mut k, End::Failed(Trouble::Other), false, now);
        assert!(!due(&k, now + 2 * HOUR - 1) && due(&k, now + 2 * HOUR));
        for _ in 0..50 {
            ended(&mut k, End::Failed(Trouble::Other), false, now);
        }
        assert!(!due(&k, now + 24 * HOUR - 1) && due(&k, now + 24 * HOUR));
        ended(&mut k, End::Asks, false, now);
        assert!(!due(&k, now + 900 * HOUR));
        (k.asks, k.paused) = (false, true);
        assert!(!due(&k, now + 900 * HOUR));
        k = one();
        k.last = now + 5 * HOUR;
        assert!(due(&k, now), "a clock that was wrong");
    }

    #[test]
    fn it_only_ever_fetches() {
        for (sign_in, all) in [(true, false), (false, true), (false, false)] {
            let a = arguments(
                "127.1.2.3",
                &one(),
                Path::new("/in"),
                Path::new("/s"),
                sign_in,
                all,
            );
            assert_eq!(a[..2], ["--webui-host", "127.1.2.3"]);
            for bad in ["delete", "prune", "keep-icloud", "keyring"] {
                assert!(!a.iter().any(|x| x.contains(bad)), "{a:?}");
            }
            assert_eq!(a.contains(&"--auth-only".into()), sign_in);
            assert_eq!(a.contains(&"--until-found".into()), !sign_in && !all);
        }
        let at = an_address();
        let ip: std::net::Ipv4Addr = at.parse().unwrap();
        assert!(ip.is_loopback() && at != "127.0.0.1");
    }

    #[test]
    fn reads_what_the_program_says() {
        assert_eq!(version("version:1.37.1, commit sha:fe65"), Some([1, 37, 1]));
        assert_eq!(version("usage"), None);
        assert_eq!(how(r#"{"state":"need_password"}"#), Now::Asks);
        assert_eq!(how(r#"{"state":"need_mfa"}"#), Now::Asks);
        assert_eq!(how(r#"{"state":"checking_password"}"#), Now::Checks);
        assert_eq!(
            how(r#"{"state":"syncing","downloaded_total":3}"#),
            Now::Copies(3)
        );
        assert_eq!(how("Not found"), Now::Quiet);
        assert_eq!(trouble("x ACCESS_DENIED y"), Trouble::Closed);
        assert_eq!(trouble("boom"), Trouble::Other);
    }

    /// A stand-in for the program, and for its page.
    #[cfg(unix)]
    fn pretend(script: &str, state: &'static str) -> Run {
        use std::io::Write;
        let page = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = page.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for mut c in page.incoming().flatten() {
                let _ = c.read(&mut [0; 2048]);
                let body = format!(r#"{{"state":"{state}","downloaded_total":4}}"#);
                let _ = write!(
                    c,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Run::with(
            Path::new("/bin/sh"),
            &["-c".into(), script.into()],
            address,
            None,
        )
        .unwrap()
    }

    #[test]
    #[cfg(unix)]
    fn a_check_ends_as_it_should() {
        let go = |script: &str, state, off: bool, full: bool| {
            follow(
                pretend(script, state),
                &|| {},
                &|| off,
                &|| full,
                &mut |_| Ok(()),
            )
        };
        let slow = "sleep 60";
        assert!(matches!(
            go("exit 0", "syncing", false, false),
            Some(End::Done)
        ));
        assert!(matches!(
            go("echo ACCESS_DENIED >&2; exit 1", "syncing", false, false),
            Some(End::Failed(Trouble::Closed))
        ));
        // (icloudpd says what's wrong where others say what goes well)
        assert!(matches!(
            go(
                "echo 'ERROR x (ACCESS_DENIED)'; exit 1",
                "syncing",
                false,
                false
            ),
            Some(End::Failed(Trouble::Closed))
        ));
        assert!(matches!(
            go(slow, "need_password", false, false),
            Some(End::Asks)
        ));
        assert!(matches!(
            go(slow, "syncing", false, true),
            Some(End::Failed(Trouble::Full))
        ));
        assert!(go(slow, "syncing", true, false).is_none());
        assert_eq!(GOT.load(Ordering::Acquire), 4);
    }

    #[test]
    #[cfg(unix)]
    fn what_it_started_is_stopped_with_it() {
        let d = tempfile::tempdir().unwrap();
        let pid = d.path().join("pid");
        let run = pretend(
            &format!("sleep 61 & echo $! > '{}'; wait", pid.display()),
            "syncing",
        );
        let from = Instant::now();
        let id = loop {
            let t = std::fs::read_to_string(&pid).unwrap_or_default();
            if let Ok(n) = t.trim().parse::<i32>() {
                break n;
            }
            assert!(from.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        };
        drop(run);
        std::thread::sleep(Duration::from_millis(300));
        let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).unwrap_or_default();
        assert!(stat.is_empty() || stat.contains(") Z "), "{stat}");
    }
}
