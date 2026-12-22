// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! OneDrive, through DriveDeck's accounts: the files from the account's synced folder; Microsoft
//! Graph (recycle bin, versions, online-only items) comes with deleting and editing.

use drivedeck_core::tr;
use std::path::Path;

use drivedeck_core::core::{ClientConfig, app_dir};

use super::sources::Source;

/// DriveDeck's accounts, as its settings list them (read only: Photos never writes them).
pub fn accounts() -> Vec<Source> {
    accounts_in(&app_dir().join("settings.json"))
}

/// "personal", "business" or "sharepoint", as DriveDeck knows an account; "" if it doesn't yet.
pub fn kind(id: &str) -> String {
    std::fs::read_to_string(app_dir().join("settings.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| Some(v["accounts"].get(id)?["kind"].as_str()?.to_string()))
        .unwrap_or_default()
}

/// Of all the accounts DriveDeck has, whether they're here or not.
pub fn kinds() -> Vec<String> {
    let text = std::fs::read_to_string(app_dir().join("settings.json")).unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let all = v["accounts"].as_object().into_iter().flatten();
    all.map(|(_, a)| a["kind"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn accounts_in(settings: &Path) -> Vec<Source> {
    let Ok(text) = std::fs::read_to_string(settings) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(map) = v["accounts"].as_object() else {
        return Vec::new();
    };
    // (an account hidden in DriveDeck stays hidden here; it is still told about, so that a folder
    // around it doesn't bring its photos in)
    let hidden = |dir: &str| {
        v["hidden"]
            .as_array()
            .is_some_and(|h| h.iter().any(|x| x.as_str() == Some(dir)))
    };
    map.iter()
        .map(|(confdir, prefs)| {
            let dir = Path::new(confdir);
            let name = shown_name(dir, prefs["name"].as_str(), prefs["kind"].as_str());
            Source {
                id: confdir.clone(),
                name,
                root: ClientConfig::load(dir).sync_dir(),
                skip: Vec::new(),
                hidden: hidden(confdir),
            }
        })
        .collect()
}

/// What an account is called, as DriveDeck decides it: the name it was given, else its kind, else
/// what sets its settings folder apart ("onedrive-work" is "work").
fn shown_name(dir: &Path, name: Option<&str>, kind: Option<&str>) -> String {
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        return n.to_string();
    }
    let base = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if base == "onedrive" {
        return match kind {
            Some("personal") => tr!("Personal"),
            Some("business") => tr!("Work or school"),
            _ => "OneDrive".into(),
        };
    }
    let rest = base
        .trim_start_matches("onedrive")
        .trim_start_matches(['-', '_', '.']);
    if rest.is_empty() { base } else { rest.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{Caps, Entry, Storage};
    use std::fs;

    #[test]
    fn accounts_have_names_people_know_and_hidden_ones_stay_hidden() {
        let n = |dir: &str, name, kind| shown_name(Path::new(dir), name, kind);
        assert_eq!(n("/c/onedrive", Some("Family"), Some("personal")), "Family");
        assert_eq!(n("/c/onedrive", Some("  "), Some("personal")), "Personal");
        assert_eq!(n("/c/onedrive", None, Some("business")), "Work or school");
        assert_eq!(n("/c/onedrive", None, None), "OneDrive");
        assert_eq!(n("/c/onedrive-work", None, None), "work");
        assert_eq!(n("/c/onedrive-", None, None), "onedrive-");

        let f = std::env::temp_dir().join(format!("ddp-hidden-{}.json", std::process::id()));
        fs::write(
            &f,
            r#"{"accounts": {"/c/onedrive": {}, "/c/onedrive-old": {}}, "hidden": ["/c/onedrive-old"]}"#,
        )
        .unwrap();
        let ids: Vec<String> = super::super::sources::chosen(&Default::default(), &accounts_in(&f))
            .into_iter()
            .map(|a| a.id)
            .collect();
        fs::remove_file(&f).unwrap();
        assert_eq!(ids, ["/c/onedrive"]);
    }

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
        assert_eq!((od.name(), od.root.as_path()), ("Personal", root.as_path()));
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
