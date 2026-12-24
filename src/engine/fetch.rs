// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fetches the files some features need, once: only when they're turned on, and never used unless
//! they're exactly what they should be.

use drivedeck_core::tr;
use std::borrow::Borrow;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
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
