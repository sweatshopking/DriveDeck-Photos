// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Photos with a real Nextcloud server and a made-up account: tools/nextcloud-server.sh starts one and
//! runs this, in folders of its own.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use drivedeck_core::nextcloud::{self as nc, Account, Over};
use drivedeck_photos::changes::{self, Change, Target};
use drivedeck_photos::library::Library;
use drivedeck_photos::storage::sources::Source;
use drivedeck_photos::{online, storage};

/// A picture that nobody took: every number gives another one.
fn picture(n: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(640, 480, |x, y| {
        image::Rgb([n.wrapping_mul(40), (x / 3) as u8, (y / 2) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

struct Try {
    there: Account,
    source: Source,
    lib: Library,
    file: PathBuf,
    trash: PathBuf,
    top: String,
}

const DAY: i64 = 1_700_000_000;

impl Try {
    fn put(&self, path: &str, n: u8) {
        let p = format!("{}/{path}", self.top);
        self.there
            .put(&p, &picture(n), Over::Nothing, DAY + i64::from(n))
            .unwrap();
    }
    fn path(&self, p: &str) -> String {
        format!("{}/{p}", self.top)
    }
    fn at(&self, p: &str) -> Target {
        Target {
            account: self.source.id.clone(),
            root: self.source.root.clone(),
            path: self.path(p),
        }
    }
    fn id(&self, p: &str) -> Option<i64> {
        self.lib.id_of(&self.source.id, &self.path(p)).unwrap()
    }
    fn is_there(&self, p: &str) -> bool {
        self.there.one(&self.path(p)).is_ok()
    }
    fn hearted(&self, p: &str) -> bool {
        self.id(p)
            .is_some_and(|i| self.lib.hearts().unwrap().contains(&i))
    }
    fn hearted_there(&self, p: &str) -> bool {
        self.there.one(&self.path(p)).unwrap().favourite
    }
    fn until(&self, what: &str, done: &dyn Fn() -> bool) {
        let from = Instant::now();
        while !done() {
            assert!(from.elapsed() < Duration::from_secs(40), "{what}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    /// Looks at the server again, and waits till that shows.
    fn again(&self, what: &str, done: &dyn Fn() -> bool) {
        online::look_again();
        self.until(what, done);
    }
    fn undo(&self, c: Change) {
        let (_, left) = changes::undo(&self.lib, c, &self.trash);
        assert_eq!(left.map(|l| l.1), None);
    }
    fn bin(&self) -> Vec<String> {
        let all = self.lib.in_cloud_bin(&self.source.id).unwrap();
        all.into_iter()
            .filter_map(|b| {
                b.path
                    .strip_prefix(&format!("{}/", self.top))
                    .map(String::from)
            })
            .collect()
    }
}

fn ok(o: changes::Outcome) -> Change {
    assert_eq!(o.1, None);
    o.0
}

fn begin() -> Try {
    let there = nc::accounts()
        .into_iter()
        .next()
        .expect("run it as the script says");
    let home = |h: &str| there.server.contains(h);
    assert!(
        home("//127.0.0.1") || home("//localhost"),
        "only a test server"
    );
    let source = storage::accounts()
        .into_iter()
        .find(|a| a.id == there.id())
        .unwrap();
    let data = drivedeck_core::core::data_home();
    let top = format!("Try {} # é&", std::process::id());
    std::fs::create_dir_all(&data).unwrap();
    let file = data.join("library.db");
    Try {
        lib: Library::open(&file).unwrap(),
        file,
        trash: data.join("trash"),
        there,
        source,
        top,
    }
}

#[test]
#[ignore]
fn all_of_it() {
    let t = begin();
    t.there
        .make_folder(&format!("{}/Trips/North", t.top))
        .unwrap();
    for (n, p) in [
        "a.jpg",
        "Trips/b.jpg",
        "Trips/c.jpg",
        "Trips/North/d.jpg",
        "e.jpg",
    ]
    .iter()
    .enumerate()
    {
        t.put(p, n as u8);
    }
    let dated = std::fs::read(std::env::var("DDP_DATED").expect("a photo with a date")).unwrap();
    t.there
        .put(&t.path("Trips/dated.jpg"), &dated, Over::Nothing, DAY)
        .unwrap();
    t.there
        .put(&t.path("notes.txt"), b"no photo", Over::Nothing, DAY)
        .unwrap();
    t.there
        .put(&t.path("Trips/.hidden.jpg"), &dated, Over::Nothing, DAY)
        .unwrap();
    t.there.set_favourite(&t.path("a.jpg"), true).unwrap();

    // ---- the first look ----
    let mut source = t.source.clone();
    source.skip = std::env::var("DDP_SKIP")
        .map(|s| vec![s])
        .unwrap_or_default();
    online::watch(&t.file, std::slice::from_ref(&source), || {});
    t.until("the list never came", &|| {
        t.lib.cloud_done(&source.id).unwrap() && t.id("e.jpg").is_some()
    });
    for p in [
        "a.jpg",
        "Trips/b.jpg",
        "Trips/North/d.jpg",
        "Trips/dated.jpg",
    ] {
        assert!(t.id(p).is_some(), "{p}");
    }
    assert!(t.id("notes.txt").is_none() && t.id("Trips/.hidden.jpg").is_none());
    t.until("a photo says when it was taken", &|| {
        let id = t.id("Trips/dated.jpg").unwrap();
        t.lib
            .timeline()
            .unwrap()
            .iter()
            .any(|i| i.id == id && i.dated)
    });
    t.until("a favourite there is one here", &|| t.hearted("a.jpg"));

    // ---- pictures ----
    let far = |p: &str| online::far(&source.root.join(t.path(p))).expect(p);
    let small = online::preview(&far("a.jpg")).unwrap();
    assert!(image::open(small).unwrap().width() > 100);
    let whole = online::file(&far("a.jpg"), &mut |_| true).unwrap().unwrap();
    assert_eq!(std::fs::read(whole).unwrap(), picture(0));

    // ---- hearts, both ways ----
    let id = |p: &str| t.id(p).unwrap();
    t.lib.set_hearts(&[id("Trips/b.jpg")], true).unwrap();
    t.until("a heart here is a favourite there", &|| {
        t.hearted_there("Trips/b.jpg")
    });
    t.there.set_favourite(&t.path("a.jpg"), false).unwrap();
    t.again("taken away there", &|| !t.hearted("a.jpg"));
    assert!(t.hearted("Trips/b.jpg"));
    // a private one tells nobody anything
    t.lib.set_private(&[id("Trips/c.jpg")], true).unwrap();
    t.lib
        .set_hearts(&[id("Trips/c.jpg"), id("e.jpg")], true)
        .unwrap();
    t.until("the other one", &|| t.hearted_there("e.jpg"));
    assert!(!t.hearted_there("Trips/c.jpg"));

    // ---- deleting and undoing ----
    let gone = ok(changes::delete_all(
        &t.lib,
        vec![t.at("e.jpg"), t.at("Trips/b.jpg")],
        &t.trash,
    ));
    assert!(!t.is_there("e.jpg") && !t.is_there("Trips/b.jpg") && t.id("e.jpg").is_none());
    assert_eq!(t.bin().len(), 2);
    t.undo(gone);
    assert!(t.is_there("e.jpg") && t.is_there("Trips/b.jpg") && t.bin().is_empty());
    assert!(
        t.hearted("e.jpg") && t.hearted("Trips/b.jpg"),
        "still favourites"
    );
    // by someone else: it's in the bin here too, and comes back from there
    t.there.delete(&t.path("a.jpg"), "").unwrap();
    if t.there.can().unwrap().bin {
        t.again("deleted there", &|| {
            t.id("a.jpg").is_none() && t.bin() == ["a.jpg"]
        });
        let f = t.lib.in_cloud_bin(&source.id).unwrap().remove(0).far;
        t.undo(Change::DeletedOnline(Vec::new(), vec![(t.at("a.jpg"), f)]));
    } else {
        // (gone for good: nothing is promised)
        t.again("deleted there", &|| t.id("a.jpg").is_none());
        assert!(t.bin().is_empty());
        t.put("a.jpg", 0);
        t.again("another one", &|| t.id("a.jpg").is_some());
    }
    assert!(t.is_there("a.jpg") && t.id("a.jpg").is_some());

    // ---- names and folders ----
    let done = ok(changes::rename(&t.lib, t.at("e.jpg"), "sea # 100% é"));
    assert!(
        t.is_there("sea # 100% é.jpg") && !t.is_there("e.jpg") && t.hearted("sea # 100% é.jpg")
    );
    t.undo(done);
    assert!(t.is_there("e.jpg"));
    assert!(
        changes::rename(&t.lib, t.at("e.jpg"), "a").1.is_some(),
        "that name is taken"
    );
    assert!(t.is_there("e.jpg") && t.is_there("a.jpg"));
    let new = format!("{}/Trips/New/Deep", t.top);
    let done = ok(changes::move_to(
        &t.lib,
        vec![t.at("e.jpg"), t.at("a.jpg")],
        &new,
    ));
    assert!(t.is_there("Trips/New/Deep/e.jpg") && t.id("Trips/New/Deep/a.jpg").is_some());
    t.undo(done);
    assert!(t.is_there("e.jpg") && t.is_there("a.jpg") && t.id("a.jpg").is_some());
    // moved by someone else: the same photo, with its heart
    let before = id("Trips/b.jpg");
    t.there
        .move_to(&t.path("Trips"), "", &t.path("Travel"))
        .unwrap();
    t.again("a folder with another name", &|| {
        t.id("Travel/b.jpg").is_some()
    });
    assert!(t.hearted("Travel/b.jpg") && t.id("Trips/b.jpg").is_none());
    assert_eq!(id("Travel/b.jpg"), before);
    assert!(
        t.lib.private().unwrap().contains(&id("Travel/c.jpg")),
        "still private"
    );

    // ---- an edit, and another device ----
    let (new, kept) = (picture(9), t.trash.join("kept"));
    let done = changes::save_over(&t.lib, t.at("e.jpg"), &new, &kept);
    assert_eq!(t.there.part(&t.path("e.jpg"), 0, 1 << 20).unwrap(), new);
    t.undo(ok(done));
    assert_eq!(
        t.there.part(&t.path("e.jpg"), 0, 1 << 20).unwrap(),
        picture(4)
    );
    let e = t.there.one(&t.path("e.jpg")).unwrap();
    let theirs = picture(20);
    t.there
        .put(&t.path("e.jpg"), &theirs, Over::This(&e.etag), DAY + 500)
        .unwrap();
    let (_, why) = changes::save_over(&t.lib, t.at("e.jpg"), &new, &kept);
    assert!(why.is_some(), "it was changed there meanwhile");
    assert_eq!(t.there.part(&t.path("e.jpg"), 0, 1 << 20).unwrap(), theirs);
    let _ = std::fs::remove_dir_all(Path::new(&t.trash));
}

/// Runs occ on the test server, as its owner would.
fn occ(args: &str) {
    let occ = std::env::var("DDP_OCC").expect("how to run occ on the test server");
    let all = format!("{occ} {args}");
    #[cfg(not(windows))]
    let done = std::process::Command::new("sh").args(["-c", &all]).output();
    #[cfg(windows)]
    let done = {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("cmd");
        cmd.raw_arg("/C ").raw_arg(&all).output()
    };
    let done = done.unwrap();
    assert!(done.status.success(), "{args}: {done:?}");
}

/// Someone else on that server ("name:password"), with nothing but curl: `None` for a path of theirs that isn't there.
fn other(server: &str, method: &str, path: &str, more: &[&str]) -> String {
    let who = std::env::var("DDP_OTHER").expect("someone else on the test server");
    let out = std::process::Command::new("curl")
        .args(["-sSk", "--fail-with-body", "-u", &who, "-X", method])
        .args(["-H", "OCS-APIRequest: true"])
        .args(more)
        .arg(format!("{server}{path}"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{method} {path}: {said}");
    said
}

/// What others share, a server that's full, and one that's away for a while.
#[test]
#[ignore]
fn others_and_trouble() {
    let t = begin();
    let server = t.there.server.clone();
    let who = std::env::var("DDP_OTHER").unwrap();
    let who = who.split(':').next().unwrap();
    let theirs = format!("From-{}", std::process::id());
    let dav = format!("/remote.php/dav/files/{who}/{theirs}");
    let photo = std::env::temp_dir().join(format!("{theirs}.jpg"));
    std::fs::write(&photo, picture(3)).unwrap();
    other(&server, "MKCOL", &dav, &[]);
    for f in ["one.jpg", "two.jpg"] {
        let file = photo.to_str().unwrap();
        other(&server, "PUT", &format!("{dav}/{f}"), &["-T", file]);
    }
    std::fs::remove_file(&photo).unwrap();
    // (1: they may look, and nothing more)
    let shared = other(
        &server,
        "POST",
        "/ocs/v2.php/apps/files_sharing/api/v1/shares?format=json",
        &[
            "-d",
            &format!("path=/{theirs}&shareType=0&permissions=1"),
            "-d",
            &format!("shareWith={}", t.there.user),
        ],
    );
    let shared: serde_json::Value = serde_json::from_str(&shared).unwrap();
    let share = shared["ocs"]["data"]["id"].as_str().unwrap().to_string();

    t.there.make_folder(&t.top).unwrap();
    for n in 0..3 {
        t.put(&format!("{n}.jpg"), n);
    }
    let mut source = t.source.clone();
    source.skip = vec!["OneDrive/".into()];
    online::watch(&t.file, std::slice::from_ref(&source), || {});
    let id = |p: &str| t.lib.id_of(&source.id, p).unwrap();
    let one = format!("{theirs}/one.jpg");
    t.until("what's shared shows too", &|| {
        t.lib.cloud_done(&source.id).unwrap() && id(&one).is_some() && t.id("0.jpg").is_some()
    });

    // ---- shared, to look at only ----
    let at = Target {
        path: one.clone(),
        ..t.at("")
    };
    t.lib.set_hearts(&[id(&one).unwrap()], true).unwrap();
    t.until("a heart of one's own", &|| {
        t.there.one(&one).unwrap().favourite
    });
    let no = |o: changes::Outcome, what: &str| {
        let why = o.1.expect(what);
        println!("{what}: {why}");
        assert!(o.0.is_empty(), "{what}");
        assert!(t.there.one(&one).is_ok() && id(&one).is_some(), "{what}");
    };
    no(
        changes::delete_all(&t.lib, vec![at.clone()], &t.trash),
        "delete",
    );
    no(changes::rename(&t.lib, at.clone(), "mine"), "rename");
    no(
        changes::move_to(&t.lib, vec![at.clone()], &t.top),
        "move away",
    );
    let kept = t.trash.join("kept");
    no(
        changes::save_over(&t.lib, at.clone(), &picture(5), &kept),
        "change",
    );
    let (c, why) = changes::save_copy(&t.lib, at.clone(), &picture(5), "jpg");
    println!("a copy beside it: {why:?}");
    assert!(why.is_some() && c.is_empty());
    // they stop sharing: gone from here, and nobody says it was deleted
    other(
        &server,
        "DELETE",
        &format!("/ocs/v2.php/apps/files_sharing/api/v1/shares/{share}"),
        &[],
    );
    t.again("not shared any more", &|| id(&one).is_none());
    assert!(t.lib.in_cloud_bin(&source.id).unwrap().is_empty());
    assert!(t.id("1.jpg").is_some());

    // ---- a full server ----
    let user = t.there.user.clone();
    occ(&format!("user:setting {user} files quota 1KB"));
    let first = changes::save_over(&t.lib, t.at("0.jpg"), &picture(8), &kept);
    let second = changes::save_copy(&t.lib, t.at("0.jpg"), &picture(8), "jpg");
    occ(&format!("user:setting {user} files quota none"));
    println!("full: {:?}, {:?}", first.1, second.1);
    assert!(first.1.is_some() && second.1.is_some());
    assert_eq!(
        t.there.part(&t.path("0.jpg"), 0, 1 << 20).unwrap(),
        picture(0)
    );

    // ---- away for maintenance ----
    occ("maintenance:mode --on");
    let gone = changes::delete_all(&t.lib, vec![t.at("1.jpg")], &t.trash);
    online::look_again();
    std::thread::sleep(Duration::from_secs(4));
    let still = (0..3).all(|n| t.id(&format!("{n}.jpg")).is_some());
    occ("maintenance:mode --off");
    println!("away: {:?}", gone.1);
    assert!(gone.1.is_some() && still);
    t.put("late.jpg", 7);
    t.again("it's back", &|| t.id("late.jpg").is_some());
    assert!(t.is_there("1.jpg"));
}

/// A folder that's shared twice: by itself, and in another one that's shared too. The server lists it in
/// both places, with the same id.
#[test]
#[ignore]
fn shared_twice() {
    let t = begin();
    let server = t.there.server.clone();
    let who = std::env::var("DDP_OTHER").unwrap();
    let who = who.split(':').next().unwrap();
    let trips = format!("Trips-{}", std::process::id());
    let north = format!("North-{}", std::process::id());
    let dav = format!("/remote.php/dav/files/{who}/{trips}");
    let photo = std::env::temp_dir().join(format!("{trips}.jpg"));
    let put = |path: &str, n: u8| {
        std::fs::write(&photo, picture(n)).unwrap();
        let file = photo.to_str().unwrap();
        other(&server, "PUT", &format!("{dav}/{path}"), &["-T", file]);
        std::fs::remove_file(&photo).unwrap();
    };
    other(&server, "MKCOL", &dav, &[]);
    other(&server, "MKCOL", &format!("{dav}/{north}"), &[]);
    put("one.jpg", 1);
    put(&format!("{north}/two.jpg"), 2);
    // (enough in it that the folder around it is listed first)
    for n in 0..60 {
        put(&format!("{north}/more-{n}.jpg"), n);
    }
    let shares = "/ocs/v2.php/apps/files_sharing/api/v1/shares";
    let share = |path: &str| {
        let what = format!("path=/{path}&shareType=0&permissions=31");
        let with = format!("shareWith={}", t.there.user);
        let at = format!("{shares}?format=json");
        let said = other(&server, "POST", &at, &["-d", &what, "-d", &with]);
        let said: serde_json::Value = serde_json::from_str(&said).unwrap();
        said["ocs"]["data"]["id"].as_str().unwrap().to_string()
    };
    let whole = share(&trips);
    share(&format!("{trips}/{north}"));
    let there = |p: &str| t.there.one(p).map(|e| e.id).ok();
    let (alone, inside) = (north.clone(), format!("{trips}/{north}"));
    assert!(there(&alone).is_some() && there(&alone) == there(&inside));

    online::watch(&t.file, std::slice::from_ref(&t.source), || {});
    let id = |p: &str| t.lib.id_of(&t.source.id, p).unwrap();
    let two = |at: &str| id(&format!("{at}/two.jpg"));
    let once = || two(&alone).is_some() != two(&inside).is_some();
    t.until("all of it is read", &|| {
        t.lib.cloud_done(&t.source.id).unwrap()
            && id(&format!("{trips}/one.jpg")).is_some()
            && once()
    });
    let first = two(&alone).is_some();
    // what comes after that still shows, and the photo stays where it was
    put("three.jpg", 3);
    put(&format!("{north}/four.jpg"), 4);
    t.again("news", &|| {
        let four = |at: &str| id(&format!("{at}/four.jpg")).is_some();
        id(&format!("{trips}/three.jpg")).is_some() && (four(&alone) || four(&inside))
    });
    assert!(once() && two(&alone).is_some() == first);
    // the folder around it isn't shared any more: the other place has it
    other(&server, "DELETE", &format!("{shares}/{whole}"), &[]);
    t.again("one place is left", &|| {
        id(&format!("{trips}/one.jpg")).is_none() && two(&alone).is_some() && two(&inside).is_none()
    });
}

/// A location written into a photo that's only there, and one photo that someone shares.
#[test]
#[ignore]
fn changed_and_shared() {
    let t = begin();
    t.there.make_folder(&t.top).unwrap();
    t.put("a.jpg", 1);
    // one photo of someone else's, put in a folder of one's own
    let server = t.there.server.clone();
    let who = std::env::var("DDP_OTHER").unwrap();
    let who = who.split(':').next().unwrap();
    let name = format!("one-{}.jpg", std::process::id());
    let photo = std::env::temp_dir().join(&name);
    std::fs::write(&photo, picture(4)).unwrap();
    let theirs = format!("/remote.php/dav/files/{who}/{name}");
    other(&server, "PUT", &theirs, &["-T", photo.to_str().unwrap()]);
    std::fs::remove_file(&photo).unwrap();
    let what = format!("path=/{name}&shareType=0&permissions=19");
    let with = format!("shareWith={}", t.there.user);
    let shares = "/ocs/v2.php/apps/files_sharing/api/v1/shares?format=json";
    other(&server, "POST", shares, &["-d", &what, "-d", &with]);
    let e = t.there.one(&name).unwrap();
    t.there
        .move_to(&name, &e.etag, &t.path("theirs.jpg"))
        .unwrap();
    online::watch(&t.file, std::slice::from_ref(&t.source), || {});
    t.until("both are there", &|| {
        t.lib.cloud_done(&t.source.id).unwrap()
            && t.id("a.jpg").is_some()
            && t.id("theirs.jpg").is_some()
    });

    // ---- a location ----
    let there = |p: &str| t.there.part(&t.path(p), 0, 1 << 20).unwrap();
    let kept = t.trash.join("before");
    let one = vec![(t.at("a.jpg"), Some((-41.0, 174.5)))];
    let (told, beside, left) = changes::tell_places(&t.lib, one, &kept).unwrap();
    assert_eq!((told.len(), beside, left.these.len()), (1, 0, 0));
    assert_ne!(there("a.jpg"), picture(1));
    let copies: Vec<PathBuf> = std::fs::read_dir(&kept)
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    assert_eq!(copies.len(), 1, "not every server keeps how it was");
    assert_eq!(std::fs::read(&copies[0]).unwrap(), picture(1));
    t.undo(Change::Places(told, kept.clone()));

    // ---- deleted: only taken off this account, or not at all ----
    let (c, why) = changes::delete_all(&t.lib, vec![t.at("theirs.jpg")], &t.trash);
    println!("someone else's: {} {why:?}", c.is_empty());
    let still = other(&server, "PROPFIND", &theirs, &["-H", "Depth: 0"]);
    assert!(still.contains("getetag"));
    assert!(c.is_empty() && why.is_some() && t.is_there("theirs.jpg"));
}

/// Photos of the same name in several folders, deleted together, some with their Live Photo's video: the
/// server's recycle bin keeps only one of a name for each second, and every one of them has to come back.
#[test]
#[ignore]
fn of_one_name() {
    let t = begin();
    let clip = std::fs::read(std::env::var("DDP_CLIP").unwrap()).unwrap();
    // (the first time Photos doesn't know yet whether the bin works, the second time it does)
    let rounds = ["one", "two"].map(|r| -> Vec<(String, Vec<u8>)> {
        (0..6u8)
            .flat_map(|n| {
                let at = format!("{r}/{n}/IMG_0001");
                [
                    (format!("{at}.jpg"), picture(n)),
                    (format!("{at}.mov"), [&clip[..], &[n]].concat()),
                ]
            })
            .collect()
    });
    for (p, bytes) in rounds.iter().flatten() {
        let p = t.path(p);
        t.there.make_folder(p.rsplit_once('/').unwrap().0).unwrap();
        t.there.put(&p, bytes, Over::Nothing, DAY).unwrap();
    }
    online::watch(&t.file, std::slice::from_ref(&t.source), || {});
    t.until("all are there", &|| {
        t.lib.cloud_done(&t.source.id).unwrap()
            && rounds.iter().flatten().all(|(p, _)| t.id(p).is_some())
    });
    for these in &rounds {
        let all = these.iter().map(|(p, _)| t.at(p)).collect();
        let from = Instant::now();
        let gone = ok(changes::delete_all(&t.lib, all, &t.trash));
        let bin = t.there.in_bin().unwrap();
        let in_bin = |p: &str| bin.iter().any(|b| b.from == t.path(p));
        let kept = these.iter().filter(|(p, _)| in_bin(p)).count();
        println!("{kept} of {} in the bin, {:?}", these.len(), from.elapsed());
        let (_, left) = changes::undo(&t.lib, gone, &t.trash);
        let back = |p: &str, bytes: &[u8]| {
            t.there
                .part(&t.path(p), 0, 1 << 24)
                .is_ok_and(|b| b == bytes)
        };
        let lost: Vec<&str> = these
            .iter()
            .filter(|(p, b)| !back(p, b))
            .map(|(p, _)| p.as_str())
            .collect();
        assert!(
            lost.is_empty(),
            "gone for good: {lost:?} {:?}",
            left.map(|l| l.1)
        );
        assert_eq!(kept, these.len());
    }
}

/// The folder of Nextcloud's own app, on a drive that isn't connected: it isn't made, or that app would find
/// it empty, and nothing in it is taken for a photo that's only online.
#[test]
#[ignore]
fn on_a_drive_that_isnt_there() {
    let mut t = begin();
    t.there.make_folder(&t.top).unwrap();
    t.put("a.jpg", 1);
    let drive = drivedeck_core::core::data_home().join("drive");
    t.source.root = drive.join("Nextcloud");
    online::watch(&t.file, std::slice::from_ref(&t.source), || {});
    t.until("the list is there", &|| {
        t.lib.cloud_done(&t.source.id).unwrap()
    });
    std::thread::sleep(Duration::from_secs(1));
    assert!(!drive.exists(), "it was made");
    assert_eq!(t.id("a.jpg"), None);
    // connected again
    std::fs::create_dir_all(&t.source.root).unwrap();
    t.again("the photo is there", &|| t.id("a.jpg").is_some());
}

/// The same photos in a folder here and on the server: one photo, whatever is done to it.
#[test]
#[ignore]
fn in_two_places() {
    let t = begin();
    let here = drivedeck_core::core::data_home().join("Synced");
    std::fs::create_dir_all(here.join("Trip")).unwrap();
    let source = Source {
        id: format!("folder:{}", here.display()),
        name: "Synced".into(),
        root: here.clone(),
        skip: Vec::new(),
        hidden: false,
    };
    t.there.make_folder(&t.path("Trip")).unwrap();
    for n in 0..3u8 {
        let name = format!("Trip/{n}.jpg");
        t.put(&name, n);
        std::fs::write(here.join(&name), picture(n)).unwrap();
        let when = std::time::UNIX_EPOCH + Duration::from_secs(DAY as u64 + u64::from(n));
        let f = std::fs::File::options()
            .write(true)
            .open(here.join(&name))
            .unwrap();
        f.set_modified(when).unwrap();
    }
    // (another one of that name)
    t.put("0.jpg", 9);
    let of_folder = |n: u8| Target {
        account: source.id.clone(),
        root: here.clone(),
        path: format!("Trip/{n}.jpg"),
    };
    let scan = || {
        drivedeck_photos::library::scan::scan(&t.lib, &source, &mut || {}).unwrap();
    };
    scan();
    let mut far = t.source.clone();
    far.skip = vec!["OneDrive/".into()];
    online::watch(&t.file, std::slice::from_ref(&far), || {});
    t.until("the list never came", &|| {
        t.lib.cloud_done(&far.id).unwrap() && t.id("0.jpg").is_some()
    });
    // (as the window does it whenever it reads the library)
    let shown = || {
        let mut all = t.lib.timeline().unwrap();
        let top = format!("{}/", t.top);
        all.retain(|i| i.account == source.id || i.path.starts_with(&top));
        let twins = drivedeck_photos::library::twins::find(&all);
        t.lib.twins_agree(&twins, &all).unwrap();
        all.retain(|i| !twins.contains_key(&i.id));
        let mut out: Vec<String> = all.into_iter().map(|i| i.path).collect();
        out.sort();
        out
    };
    let one_each: Vec<String> = [
        format!("{}/0.jpg", t.top),
        "Trip/0.jpg".into(),
        "Trip/1.jpg".into(),
        "Trip/2.jpg".into(),
    ]
    .into();
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    assert_eq!(shown(), sorted(one_each.clone()));

    // ---- a heart goes both ways ----
    let id = |n: u8| t.lib.id_of(&source.id, &format!("Trip/{n}.jpg")).unwrap();
    t.lib.set_hearts(&[id(1).unwrap()], true).unwrap();
    t.until("a heart here is a favourite there", &|| {
        t.hearted_there("Trip/1.jpg")
    });
    t.there.set_favourite(&t.path("Trip/2.jpg"), true).unwrap();
    t.again("and a favourite there is one here", &|| {
        let hearts = t.lib.hearts().unwrap();
        hearts.contains(&id(2).unwrap())
    });
    // private in both, and the server isn't told anything
    t.lib.set_private(&[id(0).unwrap()], true).unwrap();
    t.lib.set_hearts(&[id(0).unwrap()], true).unwrap();
    assert!(
        t.lib
            .private()
            .unwrap()
            .contains(&t.id("Trip/0.jpg").unwrap())
    );
    online::look_again();
    std::thread::sleep(Duration::from_secs(4));
    assert!(!t.hearted_there("Trip/0.jpg"));

    // ---- deleted once, gone from both, and back in both ----
    let both = |n: u8| vec![(of_folder(n), t.at(&format!("Trip/{n}.jpg")))];
    let gone = ok(changes::delete_both(
        &t.lib,
        vec![of_folder(1)],
        both(1),
        &t.trash,
    ));
    assert!(!here.join("Trip/1.jpg").exists() && !t.is_there("Trip/1.jpg"));
    let left: Vec<String> = one_each
        .iter()
        .filter(|p| *p != "Trip/1.jpg")
        .cloned()
        .collect();
    assert_eq!(shown(), sorted(left));
    t.undo(gone);
    assert!(here.join("Trip/1.jpg").exists() && t.is_there("Trip/1.jpg"));
    assert_eq!(shown(), sorted(one_each.clone()));
    assert!(t.hearted("Trip/1.jpg"));
    // whatever keeps the two alike was quicker: nothing to complain about
    t.there.delete(&t.path("Trip/2.jpg"), "").unwrap();
    let gone = ok(changes::delete_both(
        &t.lib,
        vec![of_folder(2)],
        both(2),
        &t.trash,
    ));
    assert!(t.id("Trip/2.jpg").is_none() && !here.join("Trip/2.jpg").exists());
    t.undo(gone);
    assert!(here.join("Trip/2.jpg").exists());
}

/// Pictures of what servers mostly can't draw, and a video that's played without fetching it.
#[test]
#[ignore]
fn what_it_cant_draw() {
    let t = begin();
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/engine/samples");
    t.there.make_folder(&t.top).unwrap();
    let clip = PathBuf::from(std::env::var("DDP_CLIP").expect("a short video"));
    for (name, from) in [
        ("t.heic", samples.join("t.heic")),
        ("t.avif", samples.join("t.avif")),
        ("clip.mp4", clip.clone()),
    ] {
        let b = std::fs::read(from).unwrap();
        t.there.put(&t.path(name), &b, Over::Nothing, DAY).unwrap();
    }
    online::watch(&t.file, std::slice::from_ref(&t.source), || {});
    t.until("the list never came", &|| t.id("clip.mp4").is_some());
    for name in ["t.heic", "t.avif", "clip.mp4"] {
        let f = online::far(&t.source.root.join(t.path(name))).expect(name);
        let small = online::preview(&f).map_err(|e| format!("{name}: {} {}", e.status, e.words));
        let small = image::open(small.unwrap()).unwrap();
        println!("{name}: {} x {}", small.width(), small.height());
        if name != "clip.mp4" {
            // (what the search for words reads)
            let big = online::glimpse(&f, Some(online::BIG)).unwrap().expect(name);
            assert!(big.width().max(big.height()) >= small.width());
        }
    }
    let f = online::far(&t.source.root.join(t.path("clip.mp4"))).unwrap();
    let at = online::stream(&f).unwrap();
    let from_there = at.to_string_lossy().starts_with("http");
    println!("played from there: {from_there}");
    if from_there {
        assert!(online::kept(&f).is_none(), "it was fetched");
    } else {
        assert_eq!(std::fs::read(at).unwrap(), std::fs::read(clip).unwrap());
    }
    t.until("how long it is", &|| {
        let id = t.id("clip.mp4").unwrap();
        let all = t.lib.timeline().unwrap();
        all.iter().any(|i| i.id == id && i.seconds > Some(0.0))
    });
}

/// How long a big one takes, the first time and once nothing changed.
#[test]
#[ignore]
fn how_long() {
    let t = begin();
    let from = Instant::now();
    online::watch(&t.file, std::slice::from_ref(&t.source), || {});
    t.until("the list never came", &|| {
        t.lib.cloud_done(&t.source.id).unwrap()
    });
    println!(
        "{} photos after {:?}",
        t.lib.timeline().unwrap().len(),
        from.elapsed()
    );
    t.there.make_folder(&t.top).unwrap();
    t.put("new.jpg", 1);
    let from = Instant::now();
    t.again("the new one", &|| t.id("new.jpg").is_some());
    println!(
        "a new one after {:?}: {}",
        from.elapsed(),
        t.lib.timeline().unwrap().len()
    );
}
