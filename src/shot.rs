// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pictures of the window, for checks. Only in builds with the `shots` feature, and only with the
//! made-up library inside the sandbox that tools/shot.sh makes: a real library must never end up
//! in a screenshot. Anything unexpected stops the app before a window opens.

use std::path::{Path, PathBuf};

/// Where tools/shot.sh mounts the made-up library. It doesn't exist outside the sandbox.
const BASE: &str = "/ddp-test";
const MARK: &str = "MADE-UP-LIBRARY";

#[derive(Debug, Clone)]
pub struct Shot {
    pub out: PathBuf,
    pub after: u64,
    pub tab: Option<i32>,
    pub folder: Option<i32>,
    pub open: Option<usize>,
    pub search: Option<String>,
    /// Typed after Ctrl+K, as from the keyboard.
    pub typed: Option<String>,
    /// Clicks, one after another: "right 100 200,left 120 230".
    pub clicks: Option<String>,
}

fn number<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok().and_then(|v| v.parse().ok())
}

/// The picture asked for, if one is. An error means: don't open the window at all.
pub fn from_env(roots: &[PathBuf]) -> Result<Option<Shot>, String> {
    let Some(out) = std::env::var_os("DDP_SHOT").map(PathBuf::from) else {
        return Ok(None);
    };
    let mut dirs = vec![out.parent().unwrap_or(Path::new("")).to_path_buf()];
    for name in ["HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"] {
        dirs.push(
            std::env::var_os(name)
                .map(PathBuf::from)
                .ok_or(format!("{name} isn't set"))?,
        );
    }
    dirs.extend_from_slice(roots);
    only_made_up(Path::new(BASE), &dirs)?;
    Ok(Some(Shot {
        out,
        after: number("DDP_SHOT_AFTER").unwrap_or(8),
        tab: number("DDP_SHOT_TAB"),
        folder: number("DDP_SHOT_FOLDER"),
        open: number("DDP_SHOT_OPEN"),
        search: number("DDP_SHOT_SEARCH"),
        typed: number("DDP_SHOT_TYPED"),
        clicks: number("DDP_SHOT_CLICKS"),
    }))
}

/// Every folder, with links followed, is inside the marked made-up library.
fn only_made_up(base: &Path, dirs: &[PathBuf]) -> Result<(), String> {
    if !base.join(MARK).is_file() {
        return Err("this isn't the made-up test library (use tools/shot.sh)".into());
    }
    let base = base.canonicalize().map_err(|e| e.to_string())?;
    for d in dirs {
        if !d.canonicalize().is_ok_and(|real| real.starts_with(&base)) {
            return Err("a folder is outside the made-up test library".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn refuses_anything_but_the_made_up_library() {
        let t = std::env::temp_dir().join(format!("ddp-shot-{}", std::process::id()));
        let (base, real) = (t.join("test"), t.join("real"));
        fs::create_dir_all(base.join("home")).unwrap();
        fs::create_dir_all(&real).unwrap();
        let inside = vec![base.join("home")];
        assert!(only_made_up(&base, &inside).is_err(), "no mark");
        fs::write(base.join(MARK), "").unwrap();
        assert!(only_made_up(&base, &inside).is_ok());
        assert!(only_made_up(&base, &[inside[0].clone(), real.clone()]).is_err());
        assert!(only_made_up(&base, &[base.join("missing")]).is_err());
        assert!(only_made_up(&base, &[base.join("../real")]).is_err());
        std::os::unix::fs::symlink(&real, base.join("link")).unwrap();
        assert!(
            only_made_up(&base, &[base.join("link")]).is_err(),
            "a link out"
        );
        fs::remove_dir_all(&t).unwrap();
    }
}
