// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fetches the files some features need, once: only when they're turned on, and never used unless
//! they're exactly what they should be.

use drivedeck_core::tr;
use std::borrow::Borrow;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use sha2::{Digest, Sha256};

pub struct File {
    pub name: &'static str,
    pub link: &'static str,
    pub sum: &'static str,
    pub size: u64,
}

/// Where they're kept.
pub fn folder() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/models")
}

pub fn has(dir: &Path, f: &File) -> bool {
    std::fs::metadata(dir.join(f.name)).is_ok_and(|m| m.len() == f.size)
}

/// A file that's being fetched, for as long as this is there.
struct Mine(&'static str);

static NOW: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

impl Mine {
    /// None: someone else is at it.
    fn of(name: &'static str) -> Option<Self> {
        let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
        (!now.contains(&name)).then(|| {
            now.push(name);
            Mine(name)
        })
    }
}

impl Drop for Mine {
    fn drop(&mut self) {
        let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
        now.retain(|n| *n != self.0);
    }
}

/// Fetches those that aren't there. `far`: 0 to 1 of all of them; it says whether to go on.
/// `who` needs them.
pub fn fetch(
    dir: &Path,
    files: &[impl Borrow<File>],
    who: &str,
    far: &mut dyn FnMut(f32) -> bool,
) -> Result<(), String> {
    let no = |e: std::io::Error| tr!("The files couldn't be saved: {}", e);
    std::fs::create_dir_all(dir).map_err(no)?;
    let all: u64 = files.iter().map(|m| m.borrow().size).sum();
    let mut before = 0;
    for m in files {
        let m = m.borrow();
        let to = dir.join(m.name);
        // (two features can need the same one: then it comes once)
        let _mine = loop {
            match Mine::of(m.name) {
                Some(mine) => break mine,
                None if !far(before as f32 / all as f32) => return Ok(()),
                None => std::thread::sleep(Duration::from_millis(100)),
            }
        };
        if has(dir, m) {
            before += m.size;
            continue;
        }
        if !crate::settings::online() {
            return Err(tr!(
                "Photos is set to stay offline, and {} needs some files once. Turn that off in Options for a minute, then try again.",
                who
            ));
        }
        let answer = ureq::get(m.link)
            .config()
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .timeout_recv_body(Some(Duration::from_secs(3 * 3600)))
            .build()
            .call()
            .map_err(|_| tr!("The download didn't work. Check the connection and try again."))?;
        let mut from = answer.into_body().into_reader().take(m.size + 1);
        // (straight to the disk: some are big)
        let new = to.with_extension("part");
        let mut out = std::fs::File::create(&new).map_err(no)?;
        let mut sum = Sha256::new();
        let mut part = vec![0u8; 1 << 16];
        let mut got = 0u64;
        let done = loop {
            let n = match from.read(&mut part) {
                Ok(0) => break Ok(true),
                Ok(n) => n,
                Err(_) => break Err(tr!("The download stopped halfway. Try again.")),
            };
            sum.update(&part[..n]);
            if let Err(e) = out.write_all(&part[..n]) {
                break Err(no(e));
            }
            got += n as u64;
            if !far((before + got) as f32 / all as f32) {
                break Ok(false);
            }
        };
        drop(out);
        let sum = sum
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let done = match done {
            Ok(true) if sum != m.sum => Err(tr!(
                "What was downloaded isn't what it should be, so it wasn't used."
            )),
            Ok(true) => std::fs::rename(&new, &to).map(|()| true).map_err(no),
            other => other,
        };
        if done != Ok(true) {
            let _ = std::fs::remove_file(&new);
            return done.map(|_| ());
        }
        before += m.size;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_two_features_need_comes_once() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let link = format!("http://{}/a", server.local_addr().unwrap());
        let sum = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        let one = || File {
            name: "comes-once",
            link: Box::leak(link.clone().into_boxed_str()),
            sum,
            size: 4,
        };
        std::thread::spawn(move || {
            for (n, s) in server.incoming().flatten().enumerate() {
                std::thread::spawn(move || {
                    let mut s = s;
                    let _ = s.read(&mut [0; 1024]);
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nte");
                    std::thread::sleep(Duration::from_millis(400 + 400 * n as u64));
                    let _ = s.write_all(b"st");
                });
            }
        });
        let d = tempfile::tempdir().unwrap();
        let get = || fetch(d.path(), &[one()], "", &mut |_| true);
        std::thread::scope(|s| {
            let first = s.spawn(get);
            std::thread::sleep(Duration::from_millis(200));
            let second = s.spawn(get);
            assert_eq!(first.join().unwrap(), Ok(()));
            assert_eq!(second.join().unwrap(), Ok(()));
        });
        assert_eq!(std::fs::read(d.path().join("comes-once")).unwrap(), b"test");
        // (one that's stopped while it waits)
        let mine = Mine::of("comes-once");
        assert!(mine.is_some() && Mine::of("comes-once").is_none());
        assert_eq!(fetch(d.path(), &[one()], "", &mut |_| false), Ok(()));
    }
}
