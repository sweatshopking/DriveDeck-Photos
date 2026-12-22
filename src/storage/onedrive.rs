// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! OneDrive, through DriveDeck's accounts: the files from the account's synced folder; Microsoft
//! Graph (recycle bin, versions, online-only items) comes with deleting and editing.

use std::path::{Path, PathBuf};

use drivedeck_core::core::{ClientConfig, app_dir};

use super::{Caps, Entry, Result, Storage};
use crate::engine::file_types;

pub struct OneDrive {
    /// The OneDrive client's config folder: DriveDeck's key for the account.
    id: String,
    name: String,
    root: PathBuf,
}

impl OneDrive {
    pub fn new(confdir: &Path, name: &str) -> Self {
        let root = ClientConfig::load(confdir).sync_dir();
        OneDrive {
            id: confdir.to_string_lossy().into_owned(),
            name: name.to_string(),
            root,
        }
    }

    /// The OneDrive folder on this computer.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// DriveDeck's accounts, as its settings list them (read only: Photos never writes them).
pub fn accounts() -> Vec<OneDrive> {
    accounts_in(&app_dir().join("settings.json"))
}

fn accounts_in(settings: &Path) -> Vec<OneDrive> {
    let Ok(text) = std::fs::read_to_string(settings) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(map) = v["accounts"].as_object() else {
        return Vec::new();
    };
    map.iter()
        .map(|(confdir, prefs)| {
            let dir = Path::new(confdir);
            let name = prefs["name"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    dir.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| confdir.clone())
                });
            OneDrive::new(dir, &name)
        })
        .collect()
}

impl Storage for OneDrive {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn caps(&self) -> Caps {
        // (deleting to the recycle bin, moving and saving edits arrive with Graph: step 6 and 7)
        Caps {
            list: true,
            ..Caps::default()
        }
    }

    fn list(&self, visit: &mut dyn FnMut(Entry)) -> Result<()> {
        if !self.root.is_dir() {
            return Err(super::Error::Service(format!(
                "The OneDrive folder {} isn't there. Is its drive connected?",
                self.root.display()
            )));
        }
        let walk = walkdir::WalkDir::new(&self.root)
            .follow_links(false)
            .into_iter()
            // (hidden files and folders: the client's own, editors' temporary copies)
            .filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.'));
        for e in walk.flatten() {
            if !e.file_type().is_file() {
                continue;
            }
            let p = e.path();
            let video = file_types::is_supported_video(p);
            if !video && !file_types::is_supported_picture(p) {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            let Ok(rel) = p.strip_prefix(&self.root) else {
                continue;
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            visit(Entry {
                path: rel.to_string_lossy().into_owned(),
                size: meta.len(),
                modified,
                local: Some(p.to_path_buf()),
                remote_id: None,
                video,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn lists_photos_and_videos_but_not_hidden_or_other_files() {
        let t = std::env::temp_dir().join(format!("ddp-od-{}", std::process::id()));
        let (conf, root) = (t.join("conf"), t.join("OneDrive"));
        fs::create_dir_all(root.join("Pictures/Trip")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::create_dir_all(&conf).unwrap();
        fs::write(
            conf.join("config"),
            format!("sync_dir = \"{}\"\n", root.display()),
        )
        .unwrap();
        for f in [
            "Pictures/Trip/a.JPG",
            "Pictures/b.heic",
            "Pictures/Trip/c.mp4",
            "notes.txt",
            ".hidden/d.jpg",
            "Pictures/.e.jpg",
        ] {
            fs::write(root.join(f), b"x").unwrap();
        }
        let settings = t.join("settings.json");
        fs::write(
            &settings,
            format!(
                r#"{{"accounts": {{"{}": {{"name": "Personal"}}}}}}"#,
                conf.display()
            ),
        )
        .unwrap();
        let accounts = accounts_in(&settings);
        assert_eq!(accounts.len(), 1);
        let od = &accounts[0];
        assert_eq!((od.name(), od.root()), ("Personal", root.as_path()));
        let mut seen = Vec::new();
        od.list(&mut |e| seen.push((e.path, e.video))).unwrap();
        seen.sort();
        assert_eq!(
            seen,
            [
                ("Pictures/Trip/a.JPG".into(), false),
                ("Pictures/Trip/c.mp4".into(), true),
                ("Pictures/b.heic".into(), false)
            ]
        );
        assert_eq!(
            od.caps(),
            Caps {
                list: true,
                ..Caps::default()
            }
        );
        assert!(
            od.delete(&Entry {
                path: "x".into(),
                size: 0,
                modified: 0,
                local: None,
                remote_id: None,
                video: false
            })
            .is_err()
        );

        assert!(
            accounts_in(&t.join("missing.json")).is_empty(),
            "no DriveDeck settings: no accounts, no error"
        );
        fs::write(&settings, "{broken").unwrap();
        assert!(accounts_in(&settings).is_empty());
        fs::remove_dir_all(&t).unwrap();
    }
}
