// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Accounts of Photos alone that are signed in to once more, in folders of the test's own.

use drivedeck_photos::storage::{accounts, onedrive};
use std::path::Path;

#[test]
fn signing_in_again_never_gives_one_account_the_photos_of_another() {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: the only test in this process, and nothing runs beside it yet.
    unsafe {
        std::env::set_var("HOME", home.path());
        for v in ["CONFIG", "DATA", "CACHE"] {
            std::env::set_var(format!("XDG_{v}_HOME"), home.path().join(v));
        }
    }
    // (as the client leaves it)
    let sign_in = |token: &str| {
        let dir = onedrive::new_own().unwrap();
        std::fs::write(dir.join("refresh_token"), token).unwrap();
        dir
    };
    let token = |id: &str| std::fs::read_to_string(Path::new(id).join("refresh_token")).unwrap();
    let ids = || -> Vec<String> { accounts().into_iter().map(|a| a.id).collect() };
    let first = sign_in("one").to_str().unwrap().to_string();
    onedrive::set_about(&first, "personal", "").unwrap();
    assert_eq!(
        onedrive::signed_in_again(Path::new(&first), "D1").unwrap(),
        None
    );
    onedrive::note_drive(&first, Some("D1"));
    assert_eq!(ids(), [first.as_str()]);
    // the same one again: still one account, with the new sign-in
    let again = sign_in("one, newer");
    assert_ne!(again.to_str(), Some(first.as_str()));
    let is = onedrive::signed_in_again(&again, "D1").unwrap();
    assert_eq!(is.as_deref(), Some(first.as_str()));
    assert_eq!(
        (ids(), token(&first)),
        (vec![first.clone()], "one, newer".to_string())
    );
    // somebody else: an account of its own, and the first one is as it was
    let other = sign_in("two");
    assert_eq!(onedrive::signed_in_again(&other, "D2").unwrap(), None);
    onedrive::note_drive(other.to_str().unwrap(), Some("D2"));
    assert_eq!(ids().len(), 2);
    assert_eq!(token(&first), "one, newer");
    assert_eq!(onedrive::drive_of(&first).as_deref(), Some("D1"));
    // one whose sign-in is lost: its folder isn't given to anyone else, and it can come back
    std::fs::remove_file(Path::new(&first).join("refresh_token")).unwrap();
    let third = sign_in("three");
    assert_ne!(third.to_str(), Some(first.as_str()));
    onedrive::forget_own(third.to_str().unwrap());
    let back = sign_in("one, once more");
    let is = onedrive::signed_in_again(&back, "D1").unwrap();
    assert_eq!(is.as_deref(), Some(first.as_str()));
    assert_eq!(token(&first), "one, once more");
}
