// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sharing links: view-only, made by OneDrive for one photo, video or folder, and only once the
//! person has read who can open it and pressed the button.

use drivedeck_core::tr;
use std::path::{Path, PathBuf};

use drivedeck_core::graph::{self, LinkScope};

use crate::storage::sources::Source;

/// As many links as are made at once.
pub const MOST: usize = 20;

/// Something in an account.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub account: String,
    /// "personal", "business", "sharepoint", or "" while it isn't known; "nextcloud" for one of those.
    pub kind: String,
    pub drive: Option<String>,
    /// Its path in the account.
    pub rel: String,
}

/// Where these are on OneDrive. An error, in plain words, if one of them isn't there.
pub fn spots(files: &[PathBuf], accounts: &[Source]) -> Result<Vec<Spot>, String> {
    use drivedeck_core::core::ClientConfig;
    // (one that's only online isn't on the disk: as much of its path as there is)
    let real = |p: &Path| {
        p.ancestors()
            .find(|up| up.exists())
            .and_then(|up| Some(crate::storage::real(up).join(p.strip_prefix(up).ok()?)))
            .map_or_else(|| p.to_path_buf(), |f| f.components().collect())
    };
    files
        .iter()
        .map(|f| {
            let f = real(f);
            // (an account inside another's folder: the inner one's)
            let (a, rel) = accounts
                .iter()
                .filter_map(|a| {
                    let root = real(&a.root);
                    Some((
                        a,
                        root.components().count(),
                        f.strip_prefix(&root).ok()?.to_path_buf(),
                    ))
                })
                .max_by_key(|(_, deep, _)| *deep)
                .map(|(a, _, rel)| (a, rel))
                .ok_or(tr!(
                    "Only what's in one of your accounts can be shared with a link."
                ))?;
            rel.to_str().ok_or(tr!("That file's name can't be read."))?;
            let rel = crate::storage::key(&rel);
            if rel.is_empty() {
                // (that link would show everything there is)
                return Err(tr!(
                    "That's the whole account. Share a folder inside it instead."
                ));
            }
            Ok(Spot {
                kind: match drivedeck_core::nextcloud::is_id(&a.id) {
                    true => "nextcloud".into(),
                    false => crate::storage::onedrive::kind(&a.id),
                },
                drive: ClientConfig::load(Path::new(&a.id))
                    .get("drive_id")
                    .filter(|d| !d.is_empty())
                    .map(|d| d.to_string()),
                account: a.id.clone(),
                rel,
            })
        })
        .collect()
}

/// What's said before a link is made.
pub fn before(spots: &[Spot], what: &str, folder: bool, places: usize) -> String {
    let all = |k: &[&str]| spots.iter().all(|s| k.contains(&s.kind.as_str()));
    let mut t = if all(&["personal", "nextcloud"]) {
        if folder {
            tr!(
                "Anyone who has the link can see everything in {}, also what's added to it later. They can't change it.",
                what
            )
        } else {
            tr!(
                "Anyone who has the link can see {}. They can't change it.",
                what
            )
        }
    } else if all(&["business", "sharepoint"]) {
        if folder {
            tr!(
                "People in your organization who have the link can see everything in {}, also what's added to it later. They can't change it.",
                what
            )
        } else {
            tr!(
                "People in your organization who have the link can see {}. They can't change it.",
                what
            )
        }
    // (OneDrive is asked first; it's said again, for certain, once the link is made)
    } else if folder {
        tr!(
            "Anyone who has the link, or only people in your organization for a work or school account, can see everything in {}, also what's added to it later. They can't change it.",
            what
        )
    } else {
        tr!(
            "Anyone who has the link, or only people in your organization for a work or school account, can see {}. They can't change it.",
            what
        )
    };
    let also = if folder {
        tr!("Photos can hold where they were taken. That goes along.")
    } else if places == 1 && spots.len() == 1 {
        tr!("It holds the place where it was taken. That goes along.")
    } else if places > 0 {
        tr!(
            "{n} of them holds the place where it was taken. That goes along."
                | "{n} of them hold the place where they were taken. That goes along." % places
        )
    } else {
        return t;
    };
    t.push_str(&format!("\n\n{also}"));
    t
}

/// Makes the links, in order. Off the window's thread. When one can't be made, those before it are
/// given back too: they work, so the person has to know.
pub fn make(spots: &[Spot]) -> (Vec<(String, LinkScope)>, Option<String>) {
    // (the test pictures' build never asks OneDrive for anything)
    if cfg!(feature = "shots") {
        let made = |i| {
            (
                format!("https://example.com/made-up/{i}/AbCdEfGhIjKlMnOpQrStUvWxYz0123456789"),
                LinkScope::Anyone,
            )
        };
        return ((0..spots.len()).map(made).collect(), None);
    }
    if !crate::settings::online() {
        return (
            Vec::new(),
            Some(crate::storage::said_of_all(
                spots.iter().map(|s| s.account.as_str()),
                tr!(
                    "Photos is set to stay offline. A link needs OneDrive: you can allow it in Options."
                ),
            )),
        );
    }
    let mut made = Vec::new();
    let mut key: Option<(&str, graph::Token)> = None;
    for s in spots {
        let name = s.rel.rsplit('/').next().unwrap_or(&s.rel);
        let failed = |e: String| Some(tr!("No link for “{}”: {}", name, e));
        if s.kind == "nextcloud" {
            match crate::online::nextcloud::link(&s.account, &s.rel) {
                Ok(l) => made.push((l, LinkScope::Anyone)),
                Err(e) => return (made, failed(e.words)),
            }
            continue;
        }
        if key.as_ref().is_none_or(|(a, _)| *a != s.account) {
            let at = crate::storage::onedrive::sign_in_of(&s.account);
            match graph::token(&at.unwrap_or_else(|| PathBuf::from(&s.account))) {
                Ok(t) => key = Some((&s.account, t)),
                Err(e) => return (made, Some(e)),
            }
        }
        let Some((_, t)) = &key else { break };
        match graph::create_link(t, s.drive.as_deref(), &s.rel, &s.kind, false) {
            Ok(l) => made.push(l),
            Err(e) => return (made, failed(e)),
        }
    }
    (made, None)
}

/// What's said once they're made. `spots`: what they're for.
pub fn after(spots: &[Spot], made: &[(String, LinkScope)]) -> String {
    let one = made.len() == 1;
    let who = if made.iter().all(|m| m.1 == LinkScope::Anyone) {
        if one {
            tr!("Anyone with it can look, not change anything.")
        } else {
            tr!("Anyone with them can look, not change anything.")
        }
    } else if made.iter().all(|m| m.1 == LinkScope::Organization) {
        if one {
            tr!("People in your organization with it can look, not change anything.")
        } else {
            tr!("People in your organization with them can look, not change anything.")
        }
    } else {
        tr!(
            "Anyone, or people in your organization for the work or school ones, with them can look, not change anything."
        )
    };
    let own = |s: &Spot| s.kind == "nextcloud";
    let stop = if spots.iter().any(own) {
        tr!("You can stop sharing on your Nextcloud's website, with the share button beside it.")
    } else {
        String::new()
    };
    let onedrive = if spots.iter().all(own) && !spots.is_empty() {
        String::new()
    } else {
        tr!(
            "You can stop sharing on the OneDrive website: right-click it there and choose Manage access."
        )
    };
    let all = [who, onedrive, stop];
    let all: Vec<String> = all.into_iter().filter(|t| !t.is_empty()).collect();
    all.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, root: &Path) -> Source {
        Source {
            id: id.into(),
            name: id.into(),
            root: root.into(),
            skip: Vec::new(),
            hidden: false,
        }
    }

    #[test]
    fn a_file_is_found_in_the_innermost_account_and_never_a_whole_one() {
        let d = tempfile::tempdir().unwrap();
        let inner = d.path().join("Shared/Team");
        std::fs::create_dir_all(inner.join("Trip")).unwrap();
        std::fs::write(inner.join("Trip/a b.jpg"), "x").unwrap();
        std::fs::write(d.path().join("top.jpg"), "x").unwrap();
        let all = [account("/none/a", d.path()), account("/none/b", &inner)];
        let one = |p: &Path| spots(&[p.to_path_buf()], &all).map(|mut s| s.remove(0));
        let s = one(&inner.join("Trip/a b.jpg")).unwrap();
        assert_eq!(
            (s.account.as_str(), s.rel.as_str()),
            ("/none/b", "Trip/a b.jpg")
        );
        assert_eq!(one(&d.path().join("top.jpg")).unwrap().account, "/none/a");
        assert!(one(&inner).unwrap_err().contains("whole account"));
        assert!(
            one(Path::new("/usr"))
                .unwrap_err()
                .contains("one of your accounts")
        );
    }

    #[test]
    fn it_says_who_can_look_and_that_the_place_goes_along() {
        let s = |k: &str| Spot {
            account: "/a".into(),
            kind: k.into(),
            drive: None,
            rel: "x.jpg".into(),
        };
        let t = before(&[s("personal")], "this photo", false, 1);
        assert!(
            t.starts_with("Anyone who has the link can see this photo.") && t.contains("place")
        );
        assert!(!before(&[s("personal")], "this photo", false, 0).contains("place"));
        assert!(before(&[s("business")], "this photo", false, 0).starts_with("People in your org"));
        // (not known, or some of each: never said to be safer than it may be)
        assert!(before(&[s("")], "this photo", false, 0).starts_with("Anyone"));
        assert!(
            before(&[s("business"), s("personal")], "2 photos", false, 0).starts_with("Anyone")
        );
        assert!(before(&[s("personal")], "“Trip”", true, 0).contains("added to it later"));
        let l = |k| ("https://x".to_string(), k);
        assert!(after(&[s("")], &[l(LinkScope::Organization)]).starts_with("People in your"));
        assert!(
            after(
                &[s("")],
                &[l(LinkScope::Organization), l(LinkScope::Anyone)]
            )
            .starts_with("Anyone")
        );
    }
}
