// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every change of a photo that's only online, and each taken back, against the pretend OneDrive.
//! Run by tools/test-online.sh, which starts it, in folders of its own.
#![cfg(feature = "shots")]

use drivedeck_photos::changes::{self, Change, Target};
use drivedeck_photos::library::Library;
use drivedeck_photos::{online, storage::sources};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Asks the pretend OneDrive itself, as another device would.
fn deleted_elsewhere(path: &str) {
    use std::io::{Read, Write};
    let at = std::env::var("LODG_TEST_MICROSOFT").unwrap();
    let mut c = std::net::TcpStream::connect(at.strip_prefix("http://").unwrap()).unwrap();
    let id: String = path.bytes().map(|b| format!("{b:02x}")).collect();
    write!(c, "DELETE /v1.0/me/drive/items/X!{id} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer pretend\r\nConnection: close\r\n\r\n").unwrap();
    let mut said = String::new();
    c.read_to_string(&mut said).unwrap();
    assert!(said.contains(" 204 "), "{said}");
}

#[test]
#[ignore]
fn all_of_it() {
    let top = PathBuf::from(std::env::var("DDP_PRETEND").expect("run tools/test-online.sh"));
    assert!(std::env::var("LODG_TEST_MICROSOFT").is_ok_and(|u| u.starts_with("http://127.0.0.1:")));
    let cloud = top.join("cloud");
    let source = sources::current().remove(0);
    assert!(source.root.starts_with(&top));
    let file = top.join("library.db");
    let lib = Library::open(&file).unwrap();
    online::watch(&file, std::slice::from_ref(&source), || {});
    let from = Instant::now();
    while !lib.cloud_done(&source.id).unwrap() {
        assert!(
            from.elapsed() < Duration::from_secs(40),
            "the list never came"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(500));
    let at = |p: &str| Target {
        account: source.id.clone(),
        root: source.root.clone(),
        path: p.into(),
    };
    let id = |p: &str| lib.id_of(&source.id, p).unwrap();
    let there = |p: &str| cloud.join(p).is_file();
    let trash = top.join("trash");
    // what the Recycle bin page has: paths, and how many photos a folder went with
    let bin = || -> Vec<(String, usize)> {
        let found = lib.in_cloud_bin(&source.id).unwrap().into_iter();
        found
            .map(|b| (b.path, b.folder.map_or(0, |f| f.photos)))
            .collect()
    };
    let until = |what: &str, done: &dyn Fn() -> bool| {
        let from = Instant::now();
        while !done() {
            assert!(from.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let ok = |o: changes::Outcome| {
        assert_eq!(o.1, None);
        o.0
    };
    let undo = |c: Change| {
        let (_, left) = changes::undo(&lib, c, &trash);
        assert_eq!(left.map(|l| l.1), None);
    };
    let (a, b) = ("Pictures/Far/far-10.jpg", "Pictures/Far/far-12.jpg");
    let first = id(a).expect("listed");
    lib.set_hearts(&[first], true).unwrap();
    let hearted = |p: &str| lib.hearts().unwrap().contains(&id(p).expect(p));

    // deleted, and back, still a favourite
    let c = ok(changes::delete_all(&lib, vec![at(a), at(b)], &trash));
    assert_eq!(c.things(), 2);
    assert!(!there(a) && !there(b) && id(a).is_none() && id(b).is_none());
    assert_eq!(bin(), [(a.to_string(), 0), (b.to_string(), 0)]);
    undo(c);
    assert!(there(a) && there(b) && hearted(a));
    assert!(bin().is_empty(), "out of the bin");

    // a folder deleted on another device, and got back from the Recycle bin page
    let trips = |lib: &Library| {
        let all = lib.timeline().unwrap();
        all.iter().filter(|i| i.path.starts_with("Trips/")).count()
    };
    let (all, folder) = (trips(&lib), cloud.join("Trips"));
    assert!(all > 0);
    deleted_elsewhere("Trips");
    online::look_again();
    until("the folder never went", &|| {
        !bin().is_empty() && trips(&lib) == 0
    });
    assert!(!folder.exists());
    assert_eq!(bin(), [("Trips".to_string(), all)]);
    let gone = lib.in_cloud_bin(&source.id).unwrap().remove(0);
    let c = Change::DeletedOnline(Vec::new(), vec![(at("Trips"), gone.far.clone())]);
    undo(c);
    assert!(folder.is_dir() && bin().is_empty());
    until("its photos never came back", &|| trips(&lib) == all);
    // (emptied on the website meanwhile)
    let c = Change::DeletedOnline(Vec::new(), vec![(at("Trips"), gone.far)]);
    assert!(changes::undo(&lib, c, &trash).1.is_some());

    // HDR: known once the whole file was here, and still when the list is looked at again
    let sun = "Pictures/Far/sun.jpg";
    let hdr = |lib: &Library| {
        let all = lib.timeline().unwrap();
        all.iter().find(|i| i.path == sun).expect("listed").hdr
    };
    assert_eq!(hdr(&lib), None);
    let far = online::far(&source.root.join(sun)).expect("only online");
    let file = online::file(&far, &mut |_| true).unwrap().unwrap();
    let m = drivedeck_photos::library::scan::read(&file, false).unwrap();
    assert_eq!(lib.tell_whole(&far, &m).unwrap(), id(sun));
    assert_eq!(lib.tell_whole(&far, &m).unwrap(), None, "said once");
    lib.join_cloud(
        &source.id,
        &lib.cloud_from(&source.id).unwrap().unwrap().1,
        &source.root,
        &[],
        true,
    )
    .unwrap();
    assert!(hdr(&lib).is_some());

    // renamed; a name that's taken; and back
    let c = ok(changes::rename(&lib, at(a), "Hills"));
    assert!(there("Pictures/Far/Hills.jpg") && !there(a) && hearted("Pictures/Far/Hills.jpg"));
    let (none, why) = changes::rename(&lib, at(b), "hills");
    assert!(none.is_empty() && why.is_some() && there(b));
    assert!(changes::rename(&lib, at(b), "a:b").1.is_some());
    undo(c);
    assert!(there(a) && hearted(a));

    // moved: to a new folder in a new folder, to one where the name is taken, and back
    let c = ok(changes::move_to(&lib, vec![at(a), at(b)], "New/Deep"));
    assert!(there("New/Deep/far-10.jpg") && there("New/Deep/far-12.jpg") && !there(a));
    assert!(hearted("New/Deep/far-10.jpg") && id(a).is_none());
    undo(c);
    assert!(there(a) && there(b) && hearted(a));
    std::fs::copy(cloud.join(a), cloud.join("Trips/far-10.jpg")).unwrap();
    let c = ok(changes::move_to(&lib, vec![at(a)], "Trips"));
    assert!(there("Trips/far-10 (2).jpg") && hearted("Trips/far-10 (2).jpg"));
    undo(c);
    assert!(there(a) && there("Trips/far-10.jpg"));

    // an edited copy, and one in its place; each back
    let was = std::fs::read(cloud.join(a)).unwrap();
    let new = std::fs::read(cloud.join(b)).unwrap();
    let c = ok(changes::save_copy(&lib, at(a), &new, "jpg"));
    let copy = "Pictures/Far/far-10 (edited).jpg";
    assert_eq!(std::fs::read(cloud.join(copy)).unwrap(), new);
    let when = |p: &str| {
        let i = lib.timeline().unwrap();
        i.into_iter().find(|i| i.path == p).expect("shown").when
    };
    assert_eq!(when(copy), when(a), "beside the one it's made from");
    undo(c);
    assert!(!there(copy) && id(copy).is_none() && there(a));
    let kept = top.join("originals");
    let first = id(a).unwrap();
    let c = ok(changes::save_over(&lib, at(a), &new, &kept));
    assert_eq!(std::fs::read(cloud.join(a)).unwrap(), new);
    assert_eq!(id(a), Some(first));
    assert!(hearted(a) && lib.original(first).unwrap().is_some());
    undo(c);
    assert_eq!(std::fs::read(cloud.join(a)).unwrap(), was);
    assert!(lib.original(first).unwrap().is_none());
    // (edited, and later back to the original)
    ok(changes::save_over(&lib, at(a), &new, &kept));
    ok(changes::to_original(&lib, at(a), &kept));
    assert_eq!(std::fs::read(cloud.join(a)).unwrap(), was);
    // (what's fetched now is what's there now)
    let far = online::far(&source.root.join(a)).expect("only online");
    let got = online::file(&far, &mut |_| true).unwrap().unwrap();
    assert_eq!(std::fs::read(got).unwrap(), was);

    // where it was taken: in the file there, and out of it again
    let place = |f: &[u8]| {
        std::fs::write(top.join("look.jpg"), f).unwrap();
        let m = drivedeck_photos::engine::metadata::from_path(&top.join("look.jpg")).unwrap();
        m.latitude.zip(m.longitude)
    };
    let lat = |p: &str| lib.details(id(p).unwrap()).unwrap().unwrap().latitude;
    let (told, beside) =
        changes::tell_places(&lib, vec![(at(a), Some((-41.0, 174.5)))], &kept).unwrap();
    assert_eq!((told.len(), beside), (1, 0));
    let got = place(&std::fs::read(cloud.join(a)).unwrap()).expect("in the file");
    assert!((got.0 + 41.0).abs() < 1e-4 && (got.1 - 174.5).abs() < 1e-4);
    assert!(lat(a).is_some() && hearted(a));
    undo(Change::Places(told, kept.clone()));
    assert_eq!(place(&std::fs::read(cloud.join(a)).unwrap()), None);
    assert!(lat(a).is_none() && hearted(a));

    // one that's here and one that's not, together
    let here = "Pictures/Here/far-00.jpg";
    drivedeck_photos::library::scan::scan(&lib, &source, &mut || {}).unwrap();
    let c = ok(changes::move_to(&lib, vec![at(here), at(a)], "Mixed"));
    assert!(source.root.join("Mixed/far-00.jpg").is_file() && there("Mixed/far-10.jpg"));
    undo(c);
    assert!(source.root.join(here).is_file() && there(a));
    let c = ok(changes::delete_all(&lib, vec![at(here), at(a)], &trash));
    assert!(!source.root.join(here).exists() && !there(a));
    assert!(
        there(here),
        "a file that's here is the sync's to delete there"
    );
    undo(c);
    assert!(source.root.join(here).is_file() && there(a) && hearted(a));

    // gone there already, and never touched while it's to stay offline
    std::fs::remove_file(cloud.join(b)).unwrap();
    let (_, why) = changes::delete_all(&lib, vec![at(b)], &trash);
    assert!(why.is_some() && id(b).is_none(), "not shown any more");
    let st = drivedeck_photos::settings::Settings {
        offline: true,
        ..drivedeck_photos::settings::load()
    };
    drivedeck_photos::settings::save(&st);
    let (none, why) = changes::delete_all(&lib, vec![at(a)], &trash);
    assert!(none.is_empty() && why.is_some() && there(a) && id(a).is_some());
    assert!(Path::new(&top).join("cloud-bin").is_dir());
}
