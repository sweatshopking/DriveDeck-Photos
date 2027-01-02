// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Photos notes while it's open, so that there's something to go by when it goes wrong. It's one
//! small file on this computer, and the one from before. Nothing is ever sent: "Report a bug" puts its
//! last lines into the report, without anything of the user's (`for_report`), to be read first.
//!
//! What libraries print goes into it too: mpv's, for one, says why just before it ends the whole app.

use drivedeck_core::core::cache_home;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// A new file is begun when Photos opens and this one is bigger.
const FULL: u64 = 512 << 10;
/// It's begun anew at this size while Photos is open, even if a library says the same thing all day.
const MOST: u64 = 4 << 20;
/// How many lines go along with a report, and how many characters: a link can't be longer.
const LINES: usize = 40;
const CHARS: usize = 2500;
/// Around what's the user's own: a file's name, an account's.
const OWN: (char, char) = ('‹', '›');
const LEFT_OUT: &str = "(left out)";

struct Log {
    file: File,
    at: PathBuf,
    /// Where messages went before: the terminal, or the desktop's own log.
    terminal: Option<File>,
}

static LOG: OnceLock<Log> = OnceLock::new();

/// Like `eprintln!`, and it's noted too. What's the user's own goes in as `log::own(…)`.
#[macro_export]
macro_rules! note {
    ($($what:tt)*) => { $crate::log::write(&format!($($what)*)) };
}

/// Something of the user's: it stays in the file here, and is left out of a report.
pub fn own(what: impl std::fmt::Display) -> String {
    let what = what.to_string().replace(OWN.0, "<").replace(OWN.1, ">");
    format!("{}{what}{}", OWN.0, OWN.1)
}

fn dir() -> PathBuf {
    cache_home().join("drivedeck-photos")
}

pub fn file() -> PathBuf {
    dir().join("log.txt")
}

fn before(file: &Path) -> PathBuf {
    file.with_file_name("log-before.txt")
}

/// From here on it's noted. Without this (`--scan`, tests) notes only go to the terminal.
pub fn start() {
    start_at(&file());
}

fn start_at(at: &Path) {
    let _ = at.parent().map(std::fs::create_dir_all);
    if std::fs::metadata(at).is_ok_and(|m| m.len() > FULL) {
        let _ = std::fs::rename(at, before(at));
    }
    let mut how = OpenOptions::new();
    how.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    // (nowhere to keep it: Photos opens all the same)
    let Ok(file) = how.open(at) else { return };
    let terminal = system::take_over(&file, at);
    let at = at.to_path_buf();
    if LOG.set(Log { file, at, terminal }).is_err() {
        return;
    }
    // (what libraries print goes straight into it, so nothing else would notice)
    std::thread::spawn(|| {
        while let Some(log) = LOG.get() {
            std::thread::sleep(std::time::Duration::from_secs(2));
            keep_small(&log.file, &log.at, MOST);
        }
    });
    std::panic::set_hook(Box::new(|p| {
        let what = p.payload();
        let what = (what.downcast_ref::<&str>().copied())
            .or(what.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("?");
        let at = p.location().map_or(String::new(), |l| {
            format!("{}:{}", source(l.file()), l.line())
        });
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("another");
        write(&format!("ERROR in {at} ({name}): {}", quotes_are_own(what)));
    }));
    write(&format!(
        "Photos {} opens. {}",
        env!("CARGO_PKG_VERSION"),
        crate::report::system_line()
    ));
}

/// Photos was closed as it should be. (A start with no such line before it: it ended some other way.)
pub fn end() {
    write("Photos closes");
}

pub fn write(what: &str) {
    let what = one_line(what);
    let Some(log) = LOG.get() else {
        eprintln!("{what}");
        return;
    };
    let line = format!("{} {what}\n", chrono::Local::now().format("%F %T"));
    keep_small(&log.file, &log.at, MOST);
    // (in one go: other threads, and another Photos, write there too)
    let _ = (&log.file).write_all(line.as_bytes());
    if let Some(mut t) = log.terminal.as_ref() {
        let _ = t.write_all(format!("{what}\n").as_bytes());
    }
}

fn keep_small(file: &File, at: &Path, most: u64) {
    if file.metadata().is_ok_and(|m| m.len() > most) {
        // (on Windows a file that's only ever added to can't be cut through the same door)
        let cut = match cfg!(windows) {
            true => OpenOptions::new()
                .write(true)
                .open(at)
                .and_then(|f| f.set_len(0)),
            false => file.set_len(0),
        };
        if cut.is_err() {
            return;
        }
        let _ = (&*file).write_all(b"-- it had grown too big, and starts again here --\n");
    }
}

/// On one line, and of an address only the server: what follows can hold a key to someone's files.
fn one_line(what: &str) -> String {
    let what = what.trim().replace("\r\n", "\n").replace('\n', " | ");
    let mut out = String::new();
    let mut rest = what.as_str();
    while let Some(at) = rest.find("://") {
        let (start, after) = rest.split_at(at + 3);
        out.push_str(start);
        let ends = |c: char| c.is_whitespace() || "\"'`<>)›".contains(c);
        let whole = &after[..after.find(ends).unwrap_or(after.len())];
        let server = &whole[..whole.find(['/', '?', '#']).unwrap_or(whole.len())];
        // (a name and password can stand before it)
        out.push_str(server.rsplit('@').next().unwrap_or(server));
        if server.len() < whole.len() {
            out.push_str("/…");
        }
        rest = &after[whole.len()..];
    }
    out + rest
}

/// Where in the source, without the folders of whoever built it.
fn source(file: &str) -> String {
    // (built on Windows)
    let file = file.replace('\\', "/");
    ["/registry/src/", "/git/checkouts/"]
        .iter()
        .find_map(|p| file.split_once(p)?.1.split_once('/'))
        .map_or(file.clone(), |(_, rest)| rest.to_string())
}

/// What Rust puts in quotes when something fails is often what was worked on: a text, a name.
fn quotes_are_own(what: &str) -> String {
    // (Rust's own words)
    let what = what
        .replace(
            "`Option::unwrap()` on a `None`",
            "Option::unwrap() on a None",
        )
        .replace(
            "`Result::unwrap()` on an `Err`",
            "Result::unwrap() on an Err",
        );
    let mut out = String::new();
    let mut rest = what.as_str();
    while let Some(at) = rest.find(['`', '"']) {
        let quote = &rest[at..=at];
        let inside = &rest[at + 1..];
        // (one that never ends: all the rest)
        let end = inside.rfind(quote).unwrap_or(inside.len());
        out.push_str(&rest[..at]);
        out.push_str(&own(&inside[..end]));
        rest = inside.get(end + 1..).unwrap_or("");
    }
    out + rest
}

/// The last lines, for a report: without files, folders, names, accounts, and addresses.
pub fn for_report() -> String {
    report_of(&file())
}

fn report_of(at: &Path) -> String {
    let read = |f: &Path| {
        std::fs::read(f).map_or(String::new(), |b| String::from_utf8_lossy(&b).into_owned())
    };
    let mut all = read(at);
    // (just begun: what happened is in the one before)
    if all.lines().count() < LINES {
        all = read(&before(at)) + &all;
    }
    let names: Vec<String> = ["USER", "LOGNAME", "HOSTNAME", "USERNAME", "COMPUTERNAME"]
        .iter()
        .filter_map(|n| std::env::var(n).ok())
        .chain(std::fs::read_to_string("/etc/hostname"))
        .map(|n| n.trim().to_string())
        .filter(|n| n.chars().count() > 2)
        .collect();
    let (mut lines, mut chars) = (Vec::new(), 0);
    for line in all.lines().rev().filter(|l| !l.trim().is_empty()) {
        let line: String = without_own(line, &names).chars().take(300).collect();
        chars += line.chars().count() + 1;
        if lines.len() == LINES || chars > CHARS {
            break;
        }
        lines.push(line);
    }
    lines.reverse();
    lines.join("\n")
}

fn without_own(line: &str, names: &[String]) -> String {
    // what's marked
    let mut out = String::new();
    let mut rest = line;
    while let Some((start, after)) = rest.split_once(OWN.0) {
        out.push_str(start);
        out.push_str(LEFT_OUT);
        // (cut off in the middle: all the rest)
        rest = after.split_once(OWN.1).map_or("", |(_, r)| r);
    }
    out.push_str(rest);
    // names in Photos' own texts, in any language
    // (Swedish has the same one on both sides; one that never ends: all the rest)
    if let Some(from) = out.find(['“', '„', '«', '「', '”']) {
        let to = out.rfind(['”', '“', '»', '」']).filter(|to| *to > from);
        let end = to.map_or(out.len(), |to| {
            to + out[to..].chars().next().map_or(0, char::len_utf8)
        });
        out.replace_range(from..end, LEFT_OUT);
    }
    if let Some(at) = out.to_ascii_lowercase().find("file:/") {
        out.truncate(at);
        out.push_str(LEFT_OUT);
    }
    // a path, by whoever wrote it: names can have spaces, so nobody knows where it ends
    let mut last = ' ';
    for (i, c) in out.char_indices() {
        let next = out[i + c.len_utf8()..].chars().next();
        // (not in "and/or" and "../video/repack.c")
        let begins = !last.is_alphanumeric() && !"./".contains(last);
        let path = match c {
            // ("https://" isn't one: addresses go below)
            '/' => {
                begins
                    && next.is_some_and(|n| !n.is_whitespace())
                    && !(last == ':' && next == Some('/'))
            }
            '~' => begins && next == Some('/'),
            // (Windows: C:\)
            '\\' => last == ':' || next == Some('\\'),
            _ => false,
        };
        if path {
            out.truncate(i);
            out.push_str(LEFT_OUT);
            break;
        }
        last = c;
    }
    // addresses, of the web and of mail, and who and where this is
    let word = |w: &str| {
        if w.contains("://") || w.contains('@') {
            return LEFT_OUT.to_string();
        }
        let bare = w.trim_matches(|c: char| !c.is_alphanumeric());
        if names.iter().any(|n| n.eq_ignore_ascii_case(bare)) {
            return w.replace(bare, LEFT_OUT);
        }
        w.to_string()
    };
    out.split(' ').map(word).collect::<Vec<_>>().join(" ")
}

#[cfg(unix)]
mod system {
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::OnceLock;

    /// What ends a program all at once.
    const ENDS: [libc::c_int; 5] = [
        libc::SIGABRT,
        libc::SIGSEGV,
        libc::SIGBUS,
        libc::SIGILL,
        libc::SIGFPE,
    ];

    /// All that's needed when it happens: nothing may be asked for or made then.
    struct Last {
        log: libc::c_int,
        terminal: libc::c_int,
        /// Where the log is, for whoever sits at the terminal.
        place: Vec<u8>,
        before: [libc::sigaction; ENDS.len()],
    }
    static LAST: OnceLock<Last> = OnceLock::new();

    /// What any part of Photos prints as an error goes to the log from now on, straight away: what's
    /// said just before the end is in it. Gives where that went before.
    pub fn take_over(log: &File, at: &Path) -> Option<File> {
        let log = log.as_raw_fd();
        // SAFETY: documented calls with open files; what they give is checked. Both stay open for good:
        // they're kept in a static.
        unsafe {
            let terminal = libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 3);
            let kept = (terminal >= 0).then(|| File::from_raw_fd(terminal));
            if libc::dup2(log, 2) < 0 {
                return kept;
            }
            let mut before = [std::mem::zeroed::<libc::sigaction>(); ENDS.len()];
            for (signal, was) in ENDS.iter().zip(&mut before) {
                libc::sigaction(*signal, std::ptr::null(), was);
            }
            let mut place = b"Photos ended all at once. What it noted: ".to_vec();
            place.extend_from_slice(at.as_os_str().as_bytes());
            place.push(b'\n');
            let last = Last {
                log,
                terminal,
                place,
                before,
            };
            if LAST.set(last).is_ok() {
                let mut new = std::mem::zeroed::<libc::sigaction>();
                type Handler = extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void);
                new.sa_sigaction = ended as Handler as libc::sighandler_t;
                // (a place of its own to run in: this one may be full)
                new.sa_flags = libc::SA_ONSTACK | libc::SA_SIGINFO;
                libc::sigemptyset(&mut new.sa_mask);
                for signal in ENDS {
                    libc::sigaction(signal, &new, std::ptr::null_mut());
                }
            }
            kept
        }
    }

    /// Only what's allowed in here: writing, and putting things back.
    extern "C" fn ended(signal: libc::c_int, about: *mut libc::siginfo_t, _: *mut libc::c_void) {
        let Some(last) = LAST.get() else { return };
        let (what, n): (&[u8], _) = match signal {
            libc::SIGABRT => (b"-- Photos ended all at once: abort --\n", 0),
            libc::SIGSEGV => (b"-- Photos ended all at once: segfault --\n", 1),
            libc::SIGBUS => (b"-- Photos ended all at once: bus error --\n", 2),
            libc::SIGILL => (b"-- Photos ended all at once: illegal instruction --\n", 3),
            _ => (b"-- Photos ended all at once: arithmetic error --\n", 4),
        };
        // SAFETY: all of these may be called here; the memory is a static's
        unsafe {
            libc::write(last.log, what.as_ptr().cast(), what.len());
            if last.terminal >= 0 {
                let p = &last.place;
                libc::write(last.terminal, p.as_ptr().cast(), p.len());
            }
            // it ends the way it would have, so the system's own crash reports are as they were
            if !about.is_null() && (*about).si_code <= 0 {
                // (sent, by `abort` or another program: it's sent again, and comes when this returns)
                let mut usual = std::mem::zeroed::<libc::sigaction>();
                usual.sa_sigaction = libc::SIG_DFL;
                libc::sigaction(signal, &usual, std::ptr::null_mut());
                libc::raise(signal);
            } else {
                // (something the program did: it does it again when this returns)
                libc::sigaction(signal, &last.before[n], std::ptr::null_mut());
            }
        }
    }
}

#[cfg(windows)]
mod system {
    use std::ffi::{c_int, c_uint};
    use std::fs::File;
    use std::os::windows::io::{BorrowedHandle, IntoRawHandle};
    use std::path::Path;
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{
        EXCEPTION_ACCESS_VIOLATION, EXCEPTION_ILLEGAL_INSTRUCTION, EXCEPTION_INT_DIVIDE_BY_ZERO,
        EXCEPTION_STACK_OVERFLOW, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, SetStdHandle};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
    };

    // (of Windows' own C library, which Photos and the libraries that come with it share)
    unsafe extern "C" {
        fn __acrt_iob_func(which: c_uint) -> *mut libc::FILE;
        fn _set_error_mode(how: c_int) -> c_int;
    }
    /// What a check in C finds wrong is printed, not shown in a window of its own.
    const OUT_TO_STDERR: c_int = 1;
    const UNBUFFERED: c_int = 4;

    /// The log, for the last line: nothing may be asked for or made then.
    static LAST: OnceLock<isize> = OnceLock::new();

    /// As on Linux: what any part of Photos prints as an error goes to the log from now on. Gives where that went
    /// before: nowhere, unless it was started from a terminal.
    pub fn take_over(log: &File, _: &Path) -> Option<File> {
        // SAFETY: documented calls with open files; what they give is checked. What stays is never closed.
        unsafe {
            let was = GetStdHandle(STD_ERROR_HANDLE);
            let terminal = (!was.is_null() && was != INVALID_HANDLE_VALUE)
                .then(|| BorrowedHandle::borrow_raw(was).try_clone_to_owned().ok())
                .flatten()
                .map(File::from);
            let (Ok(rust), Ok(c)) = (log.try_clone(), log.try_clone()) else {
                return terminal;
            };
            let rust = rust.into_raw_handle();
            SetStdHandle(STD_ERROR_HANDLE, rust);
            let number = libc::open_osfhandle(c.into_raw_handle() as isize, libc::O_APPEND);
            let stderr = __acrt_iob_func(2);
            if number >= 0 && !stderr.is_null() {
                // (an app with a window has none, and then there's nothing to put the log in the place of)
                if libc::fileno(stderr) < 0 {
                    libc::freopen(c"NUL".as_ptr(), c"w".as_ptr(), stderr);
                }
                if libc::fileno(stderr) >= 0 {
                    libc::dup2(number, libc::fileno(stderr));
                }
                libc::dup2(number, 2);
                libc::setvbuf(stderr, std::ptr::null_mut(), UNBUFFERED, 0);
            }
            _set_error_mode(OUT_TO_STDERR);
            if LAST.set(rust as isize).is_ok() {
                SetUnhandledExceptionFilter(Some(ended));
                type Handler = extern "C" fn(c_int);
                libc::signal(libc::SIGABRT, aborted as Handler as libc::sighandler_t);
            }
            terminal
        }
    }

    fn say(what: &[u8]) {
        if let Some(log) = LAST.get() {
            let mut n = 0;
            // SAFETY: the handle is never closed, and the text is a static's
            unsafe {
                WriteFile(
                    *log as _,
                    what.as_ptr(),
                    what.len() as u32,
                    &mut n,
                    std::ptr::null_mut(),
                );
            }
        }
    }

    /// `abort` of a library in C. (It ends Photos when this returns.)
    extern "C" fn aborted(_: c_int) {
        say(b"-- Photos ended all at once: abort --\n");
    }

    unsafe extern "system" fn ended(about: *const EXCEPTION_POINTERS) -> i32 {
        // SAFETY: Windows gives what it's about, as long as this runs
        let code = unsafe {
            about
                .as_ref()
                .and_then(|a| a.ExceptionRecord.as_ref())
                .map_or(0, |r| r.ExceptionCode)
        };
        say(match code {
            EXCEPTION_ACCESS_VIOLATION => b"-- Photos ended all at once: segfault --\n".as_slice(),
            EXCEPTION_ILLEGAL_INSTRUCTION => {
                b"-- Photos ended all at once: illegal instruction --\n"
            }
            EXCEPTION_INT_DIVIDE_BY_ZERO => b"-- Photos ended all at once: arithmetic error --\n",
            EXCEPTION_STACK_OVERFLOW => b"-- Photos ended all at once: stack overflow --\n",
            _ => b"-- Photos ended all at once: an error of another kind --\n",
        });
        // (on to whoever is next: Windows' own crash reports are as they were)
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(l: &str) -> String {
        without_own(l, &["josie".into()])
    }

    #[test]
    fn a_report_has_nothing_of_the_user() {
        // what's needed stays
        for same in [
            "drivedeck-photos: ../video/repack.c:887: repack_line: Assertion `!(w & ((1 << first->fmt[0].chroma_xs) - 1))' failed.",
            "2027-01-01 10:00:00 ERROR in src/app.rs:12 (main): called `Option::unwrap()` on a `None` value",
            "3 found / 2 read, and/or none",
        ] {
            assert_eq!(clean(same), same);
        }
        for (from, to) in [
            (
                format!("scan: {}: gone", own("Trip ‹1›/a b.jpg")),
                "scan: (left out): gone",
            ),
            ("a ‹cut off".into(), "a (left out)"),
            (
                "can't open /home/josie/My Photos/a b.jpg: no".into(),
                "can't open (left out)",
            ),
            ("open '/mnt/x y/a.jpg'".into(), "open '(left out)"),
            ("path=~/Pictures/a.jpg".into(), "path=(left out)"),
            ("at file:///home/x/a b.jpg".into(), "at (left out)"),
            ("open ‘/home/x/a b.jpg’".into(), "open ‘(left out)"),
            ("on //nas/x/a b.jpg".into(), "on (left out)"),
            ("Spara i ”Familjen Berg” nu".into(), "Spara i (left out) nu"),
            ("i ”Familjen Be".into(), "i (left out)"),
            ("at C:\\Users\\me\\a b.jpg".into(), "at C:(left out)"),
            (
                "from https://cloud.example.org/… failed".into(),
                "from (left out) failed",
            ),
            (
                "signed in as a.b@example.org now".into(),
                "signed in as (left out) now",
            ),
            ("“Trip” and “Home” are full".into(), "(left out) are full"),
            ("„Reise“ ist voll".into(), "(left out) ist voll"),
            ("for Josie: no".into(), "for (left out): no"),
        ] {
            assert_eq!(clean(&from), to);
        }
    }

    #[test]
    fn keys_in_addresses_are_never_written_down() {
        assert_eq!(
            one_line("get https://me:pw@x.org/a/b?tempauth=SECRET failed\nagain (http://y.org)"),
            "get https://x.org/… failed | again (http://y.org)"
        );
        assert_eq!(one_line("https://x.org?key=1"), "https://x.org/…");
        assert_eq!(one_line("a :// b"), "a :// b");
    }

    #[test]
    fn what_failed_may_quote_the_user() {
        let said =
            quotes_are_own("byte index 3 is not a char boundary; it is inside 'é' of `IMGé.jpg`");
        assert!(!clean(&said).contains("IMG"), "{said}");
        let said = quotes_are_own(r#"left: "a"b", right: 2"#);
        assert_eq!(clean(&said), "left: (left out), right: 2");
        assert_eq!(quotes_are_own("no end `abc"), "no end ‹abc›");
        assert_eq!(
            source("/home/x/.cargo/registry/src/index.crates.io-1/slint-1.18/lib.rs"),
            "slint-1.18/lib.rs"
        );
        assert_eq!(source(r"src\app.rs"), "src/app.rs");
        assert_eq!(
            source(r"C:\Users\x\.cargo\registry\src\index.crates.io-1\slint-1.18\lib.rs"),
            "slint-1.18/lib.rs"
        );
    }

    #[test]
    fn it_never_fills_the_disk() {
        let d = tempfile::tempdir().unwrap();
        let at = d.path().join("log.txt");
        std::fs::write(&at, "x".repeat(1000)).unwrap();
        // (opened as the log is)
        let f = OpenOptions::new().append(true).open(&at).unwrap();
        keep_small(&f, &at, 1000);
        assert_eq!(f.metadata().unwrap().len(), 1000);
        keep_small(&f, &at, 600);
        assert!(f.metadata().unwrap().len() < 100);
    }

    /// (only does something when the test below starts it, in a process of its own)
    #[test]
    fn ends_with_a_log() {
        let Some(at) = std::env::var_os("DDP_TEST_LOG").map(PathBuf::from) else {
            return;
        };
        start_at(&at);
        note!("{}: a note", own("mine.jpg"));
        let _ = std::thread::spawn(|| panic!("over `mine.jpg`")).join();
        // SAFETY: a text that ends, written as a library in C does it
        unsafe {
            let said = c"lib.c:887: Assertion failed.\n";
            libc::write(2, said.as_ptr().cast(), said.count_bytes() as _);
        }
        match std::env::var("DDP_TEST_END").as_deref() {
            // SAFETY: it's meant to end here
            #[cfg(windows)]
            Ok("abort") => unsafe { libc::abort() },
            #[cfg(unix)]
            Ok("abort") => std::process::abort(),
            // SAFETY: it's meant to end here
            Ok("segfault") => unsafe {
                std::ptr::null_mut::<u8>().write_volatile(1);
            },
            // SAFETY: sent from outside, as another program would
            #[cfg(unix)]
            Ok("sent") => unsafe {
                libc::kill(libc::getpid(), libc::SIGSEGV);
                std::thread::sleep(std::time::Duration::from_secs(5));
            },
            _ => end(),
        }
    }

    fn run(at: &Path, how: &str) -> std::process::Output {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "log::tests::ends_with_a_log", "--nocapture"])
            .env("DDP_TEST_LOG", at)
            .env("DDP_TEST_END", how)
            .output()
            .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn what_was_said_at_the_end_is_in_the_log() {
        use std::os::unix::process::ExitStatusExt;
        let d = tempfile::tempdir().unwrap();
        let ways = [
            ("abort", "abort", libc::SIGABRT),
            ("segfault", "segfault", libc::SIGSEGV),
            ("sent", "segfault", libc::SIGSEGV),
        ];
        for (how, called, signal) in ways {
            let at = d.path().join(how).join("log.txt");
            let out = run(&at, how);
            assert_eq!(
                out.status.signal(),
                Some(signal),
                "it ends as it would have"
            );
            let log = std::fs::read_to_string(&at).unwrap();
            let said = String::from_utf8_lossy(&out.stderr);
            for has in [
                "opens. ",
                "‹mine.jpg›: a note",
                "ERROR in src/log.rs:",
                "lib.c:887",
            ] {
                assert!(log.contains(has), "{has}: {log}");
            }
            let last = log.lines().last().unwrap();
            assert_eq!(last, format!("-- Photos ended all at once: {called} --"));
            // the terminal still hears of it, and where to look
            assert!(
                said.contains("a note") && said.contains("log.txt"),
                "{said}"
            );
            let report = report_of(&at);
            assert!(
                report.contains("lib.c:887") && !report.contains("mine"),
                "{report}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn what_was_said_at_the_end_is_in_the_log() {
        let d = tempfile::tempdir().unwrap();
        for (how, called) in [("abort", "abort"), ("segfault", "segfault")] {
            let at = d.path().join(how).join("log.txt");
            let out = run(&at, how);
            assert!(!out.status.success());
            let log = std::fs::read_to_string(&at).unwrap();
            for has in [
                "opens. ",
                "‹mine.jpg›: a note",
                "ERROR in src/log.rs:",
                "lib.c:887",
            ] {
                assert!(log.contains(has), "{has}: {log}");
            }
            let last = format!("-- Photos ended all at once: {called} --");
            assert!(log.lines().any(|l| l == last), "{log}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("a note"));
            let report = report_of(&at);
            assert!(!report.contains("mine"), "{report}");
        }
    }

    #[test]
    fn it_stays_small_and_goes_on_after_a_start() {
        let d = tempfile::tempdir().unwrap();
        let at = d.path().join("log.txt");
        assert!(run(&at, "").status.success());
        assert!(run(&at, "").status.success());
        let log = std::fs::read_to_string(&at).unwrap();
        assert_eq!(log.matches("Photos closes").count(), 2, "{log}");
        std::fs::write(&at, "old\n".repeat(200_000)).unwrap();
        assert!(run(&at, "").status.success());
        assert!(std::fs::metadata(&at).unwrap().len() < 5000);
        // a report of a new one has the end of the one before
        let report = report_of(&at);
        assert!(
            report.starts_with("old") && report.contains("closes"),
            "{report}"
        );
        assert!(report.lines().count() <= LINES && report.chars().count() <= CHARS);
    }
}
