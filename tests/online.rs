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
    // (someone changed it there since: that isn't written over, nor tried again)
    let theirs = [&was[..], b"theirs"].concat();
    let time = std::fs::metadata(cloud.join(a))
        .unwrap()
        .modified()
        .unwrap();
    let newer = [&new[..], b"newer"].concat();
    let again = ok(changes::save_over(&lib, at(a), &newer, &kept));
    std::fs::write(cloud.join(a), &theirs).unwrap();
    let (back, left) = changes::undo(&lib, again, &trash);
    assert!(back == 0 && left.expect("not taken back").0.is_empty());
    assert_eq!(std::fs::read(cloud.join(a)).unwrap(), theirs);
    std::fs::write(cloud.join(a), &new).unwrap();
    let f = std::fs::File::options()
        .write(true)
        .open(cloud.join(a))
        .unwrap();
    f.set_modified(time).unwrap();
    undo(c);
    assert_eq!(std::fs::read(cloud.join(a)).unwrap(), was);
    assert!(lib.original(first).unwrap().is_none());
    // (a place written in it after the edit, and both taken back one after the other)
    let c = ok(changes::save_over(&lib, at(a), &new, &kept));
    let one = vec![(at(a), Some((47.6, -122.4)))];
    let (done, _, unsaved) = changes::tell_places(&lib, one, &kept).unwrap();
    assert!(done.len() == 1 && unsaved.these.is_empty());
    assert_ne!(std::fs::read(cloud.join(a)).unwrap(), new);
    let on_map = |p: &str| {
        let i = id(p).expect("shown");
        lib.coordinates().unwrap().into_iter().any(|x| x.0 == i)
    };
    assert!(on_map(a));
    undo(Change::Places(done, kept.clone()));
    assert!(!on_map(a), "off the map again");
    undo(c);
    assert_eq!(std::fs::read(cloud.join(a)).unwrap(), was);
    // (each came through, but the answer was lost on the way: done once, and known)
    let lose = |what: &str| std::fs::write(top.join(format!("lose-{what}")), "").unwrap();
    lose("put");
    let c = ok(changes::save_copy(&lib, at(a), &new, "jpg"));
    assert!(there(copy) && !there("Pictures/Far/far-10 (edited) (2).jpg"));
    lose("delete");
    undo(c);
    assert!(!there(copy) && !top.join("lose-delete").exists());
    lose("put");
    let c = ok(changes::save_over(&lib, at(a), &new, &kept));
    assert_eq!(std::fs::read(cloud.join(a)).unwrap(), new);
    undo(c);
    assert_eq!(std::fs::read(cloud.join(a)).unwrap(), was);
    assert!(!top.join("lose-put").exists());
    // (a copy of a private one is private from the start)
    lib.set_private(&[id(a).unwrap()], true).unwrap();
    let c = ok(changes::save_copy(&lib, at(a), &new, "jpg"));
    assert!(lib.private().unwrap().contains(&id(copy).unwrap()));
    undo(c);
    lib.set_private(&[id(a).unwrap()], false).unwrap();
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
    let (told, beside, left) =
        changes::tell_places(&lib, vec![(at(a), Some((-41.0, 174.5)))], &kept).unwrap();
    assert_eq!((told.len(), beside, left.these.len()), (1, 0, 0));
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

    // files from elsewhere: straight online, a big one in pieces with an answer lost on the way
    let mine = top.join("camera");
    std::fs::create_dir_all(mine.join("Day 2")).unwrap();
    let big: Vec<u8> = (0..25_000_000u32).map(|n| (n * 7 / 3) as u8).collect();
    std::fs::write(mine.join("clip.mp4"), &big).unwrap();
    std::fs::copy(source.root.join(here), mine.join("far-10.jpg")).unwrap();
    std::fs::copy(source.root.join(here), mine.join("Day 2/a: b.jpg")).unwrap();
    let when = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let mut new = Vec::new();
    for (f, d) in [
        ("clip.mp4", ""),
        ("far-10.jpg", ""),
        ("Day 2/a: b.jpg", "Day 2"),
    ] {
        let file = mine.join(f);
        let open = std::fs::File::options().append(true).open(&file).unwrap();
        open.set_modified(when).unwrap();
        let size = open.metadata().unwrap().len();
        new.push(changes::New {
            file,
            dir: d.into(),
            size,
        });
    }
    let total: u64 = new.iter().map(|n| n.size).sum();
    let sent = std::sync::atomic::AtomicU64::new(0);
    let far = |n: u64| {
        sent.fetch_max(n, std::sync::atomic::Ordering::Relaxed);
        true
    };
    let add = |new: &[changes::New]| {
        let r = changes::add(&lib, &at(""), "New/Trip", new, false, &far);
        assert_eq!(r.problem, None);
        (r.change, r.same)
    };
    let (c, same) = add(&new);
    assert_eq!((c.len(), same), (3, 0));
    assert_eq!(sent.load(std::sync::atomic::Ordering::Relaxed), total);
    assert_eq!(std::fs::read(cloud.join("New/Trip/clip.mp4")).unwrap(), big);
    for p in [
        "New/Trip/clip.mp4",
        "New/Trip/far-10.jpg",
        "New/Trip/Day 2/a- b.jpg",
    ] {
        assert!(there(p) && id(p).is_some(), "{p}");
        let is = std::fs::metadata(cloud.join(p))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(is, when, "{p}");
    }
    // (again: nothing twice. And another one with a name that's taken)
    let (none, same) = add(&new);
    assert_eq!((none.len(), same), (0, 3));
    std::fs::write(
        mine.join("far-10.jpg"),
        std::fs::read(cloud.join(a)).unwrap(),
    )
    .unwrap();
    let size = std::fs::metadata(mine.join("far-10.jpg")).unwrap().len();
    let other = changes::New {
        size,
        ..new[1].clone()
    };
    let (second, _) = add(std::slice::from_ref(&other));
    assert_eq!(add(&[other]).1, 1, "not a third time");
    assert!(there("New/Trip/far-10 (2).jpg") && id("New/Trip/far-10 (2).jpg").is_some());
    // (only one of a pair came through the last time: the other goes with it, whatever number it has)
    std::fs::write(mine.join("far-10.mp4"), b"its video").unwrap();
    let pair = [
        changes::New {
            size,
            ..new[1].clone()
        },
        changes::New {
            file: mine.join("far-10.mp4"),
            size: 9,
            ..new[1].clone()
        },
    ];
    std::fs::write(cloud.join("New/Trip/far-10.mp4"), b"another's").unwrap();
    let (video, one) = add(&pair);
    assert_eq!((video.len(), one), (1, 1));
    assert!(there("New/Trip/far-10 (2).mp4"));
    // (deleted there a moment ago, which isn't known here yet: it isn't "there already")
    std::fs::rename(cloud.join("New/Trip/clip.mp4"), top.join("away.mp4")).unwrap();
    let (again, _) = add(&new[..1]);
    assert!(again.len() == 1 && there("New/Trip/clip.mp4"));
    undo(second);
    undo(c);
    assert!(!there("New/Trip/clip.mp4") && id("New/Trip/clip.mp4").is_none());
    assert!(mine.join("clip.mp4").is_file(), "the files themselves stay");
    // (stopped halfway: nothing of it is there)
    let r = changes::add(&lib, &at(""), "New/Trip", &new[..1], false, &|n| {
        n < 11_000_000
    });
    assert!(r.change.is_empty() && r.problem.is_none() && !there("New/Trip/clip.mp4"));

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
