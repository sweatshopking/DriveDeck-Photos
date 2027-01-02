// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Photos with files that are only online, as OneDrive's own program shows them on Windows: they're listed, and whoever reads one has
//! it fetched. This test is such a program itself, with Windows' own interface for these (cfapi), in a temporary folder: it makes fifty
//! of them and counts what's fetched. Nobody asked for any, so none may be; and only the one that's opened then is.
#![cfg(windows)]

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use drivedeck_core::core::wide;
use drivedeck_photos::engine::only_online::{self, Picture};
use drivedeck_photos::engine::thumbnailify::Thumbnailer;
use drivedeck_photos::engine::thumbs;
use drivedeck_photos::glance::{self, Glance};
use drivedeck_photos::library::{Library, scan};
use drivedeck_photos::storage::Storage;
use drivedeck_photos::storage::files;
use drivedeck_photos::storage::sources::Source;
use windows_sys::Win32::Storage::CloudFilters::*;
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO};
use windows_sys::core::GUID;

/// Which files were asked for (their numbers), and what's in every one of them.
static FETCHED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static PICTURE: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn fetched() -> Vec<u32> {
    let mut all = FETCHED.lock().unwrap().clone();
    all.sort();
    all.dedup();
    all
}

/// Somebody reads a file that isn't here: it's noted, and what was asked for is handed over.
unsafe extern "system" fn fetch(
    info: *const CF_CALLBACK_INFO,
    params: *const CF_CALLBACK_PARAMETERS,
) {
    // SAFETY: Windows hands over both, and for this kind of call the parameters are those of a fetch; the identity is the number each
    // file was made with
    unsafe {
        let (info, asked) = (&*info, &(*params).Anonymous.FetchData);
        FETCHED
            .lock()
            .unwrap()
            .push(info.FileIdentity.cast::<u32>().read_unaligned());
        let all = PICTURE.lock().unwrap().clone();
        let (at, long) = (asked.RequiredFileOffset, asked.RequiredLength);
        let what = CF_OPERATION_INFO {
            StructSize: size_of::<CF_OPERATION_INFO>() as u32,
            Type: CF_OPERATION_TYPE_TRANSFER_DATA,
            ConnectionKey: info.ConnectionKey,
            TransferKey: info.TransferKey,
            RequestKey: info.RequestKey,
            ..std::mem::zeroed()
        };
        let mut with: CF_OPERATION_PARAMETERS = std::mem::zeroed();
        let head = std::mem::offset_of!(CF_OPERATION_PARAMETERS, Anonymous);
        with.ParamSize = (head + size_of::<CF_OPERATION_PARAMETERS_0_0>()) as u32;
        with.Anonymous.TransferData = CF_OPERATION_PARAMETERS_0_0 {
            Buffer: all.as_ptr().add(at as usize).cast(),
            Offset: at,
            Length: long,
            ..std::mem::zeroed()
        };
        CfExecute(&what, &mut with);
    }
}

/// The folder that's kept the same as "online", for as long as this is there.
struct Cloud {
    root: PathBuf,
    connection: CF_CONNECTION_KEY,
}

fn fine(what: &str, result: i32) {
    assert!(result >= 0, "{what}: {result:#010x}");
}

impl Cloud {
    fn new(root: &Path) -> Self {
        let at = wide(root).unwrap();
        let text = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
        let (name, version) = (text("DriveDeck Photos test"), text("1"));
        // SAFETY: (all of it) every pointer is to something of ours that lives through the call, and every size is what it's said to be
        unsafe {
            let who = CF_SYNC_REGISTRATION {
                StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32,
                ProviderName: name.as_ptr(),
                ProviderVersion: version.as_ptr(),
                ProviderId: GUID::from_u128(0x5d1f_90a4_6c7e_4c39_9d0b_2f1f_8f0e_11aa),
                ..std::mem::zeroed()
            };
            let mut how: CF_SYNC_POLICIES = std::mem::zeroed();
            how.StructSize = size_of::<CF_SYNC_POLICIES>() as u32;
            how.Hydration.Primary = CF_HYDRATION_POLICY_FULL;
            how.Population.Primary = CF_POPULATION_POLICY_ALWAYS_FULL;
            fine(
                "register",
                CfRegisterSyncRoot(at.as_ptr(), &who, &how, CF_REGISTER_FLAG_NONE),
            );
            let calls = [
                CF_CALLBACK_REGISTRATION {
                    Type: CF_CALLBACK_TYPE_FETCH_DATA,
                    Callback: Some(fetch),
                },
                CF_CALLBACK_REGISTRATION {
                    Type: CF_CALLBACK_TYPE_NONE,
                    Callback: None,
                },
            ];
            let mut connection: CF_CONNECTION_KEY = std::mem::zeroed();
            let nothing: *const c_void = std::ptr::null();
            let done = CfConnectSyncRoot(
                at.as_ptr(),
                calls.as_ptr(),
                nothing,
                CF_CONNECT_FLAG_NONE,
                &mut connection,
            );
            fine("connect", done);
            Cloud {
                root: root.into(),
                connection,
            }
        }
    }

    /// A file that's only online.
    fn put(&self, dir: &str, name: &str, number: u32) -> PathBuf {
        let at = self.root.join(dir);
        std::fs::create_dir_all(&at).unwrap();
        let (base, file) = (
            wide(&at).unwrap(),
            name.encode_utf16().chain([0]).collect::<Vec<u16>>(),
        );
        // (2026-05-01 and so many days, in tenths of millionths of a second since 1601)
        let when = (1_777_593_600 + i64::from(number) * 86_400 + 11_644_473_600) * 10_000_000;
        // SAFETY: as above
        unsafe {
            let mut new: CF_PLACEHOLDER_CREATE_INFO = std::mem::zeroed();
            new.RelativeFileName = file.as_ptr();
            new.FsMetadata.FileSize = PICTURE.lock().unwrap().len() as i64;
            new.FsMetadata.BasicInfo = FILE_BASIC_INFO {
                CreationTime: when,
                LastAccessTime: when,
                LastWriteTime: when,
                ChangeTime: when,
                FileAttributes: FILE_ATTRIBUTE_NORMAL,
            };
            new.FileIdentity = (&raw const number).cast();
            new.FileIdentityLength = size_of::<u32>() as u32;
            new.Flags = CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC;
            fine(
                "create",
                CfCreatePlaceholders(base.as_ptr(), &mut new, 1, 0, std::ptr::null_mut()),
            );
            fine("created", new.Result);
        }
        at.join(name)
    }
}

impl Drop for Cloud {
    fn drop(&mut self) {
        let at = wide(&self.root).unwrap();
        // SAFETY: as above; nothing is asked of it after this
        unsafe {
            CfDisconnectSyncRoot(self.connection);
            CfUnregisterSyncRoot(at.as_ptr());
        }
    }
}

#[test]
fn nothing_is_fetched_but_what_is_opened() {
    let d = tempfile::tempdir().unwrap();
    let mut out = std::io::Cursor::new(Vec::new());
    let img = image::RgbImage::from_fn(900, 600, |x, y| {
        image::Rgb([(x / 4) as u8, (y / 3) as u8, 90])
    });
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    *PICTURE.lock().unwrap() = out.into_inner();
    let root = d.path().join("OneDrive");
    std::fs::create_dir(&root).unwrap();
    let cloud = Cloud::new(&root);
    let mut all = Vec::new();
    for n in 0..50u32 {
        // (among them what's told from program code by reading it, and kinds that aren't shown yet)
        let ext = ["jpg", "jpg", "png", "ts", "heic"][n as usize % 5];
        let dir = ["", "Ausflug Zürich", "Ausflug Zürich/日本"][n as usize % 3];
        all.push(cloud.put(dir, &format!("Bild {n:02}.{ext}"), n));
    }
    let still = |but: usize| {
        let away = all.iter().filter(|f| files::is_online_only(f)).count();
        assert_eq!(away, all.len() - but, "fetched: {:?}", fetched());
    };
    still(0);

    // the scan: they're all there, with name, size and date
    let source = Source::added(&root.to_string_lossy());
    let lib = Library::open(&d.path().join("library.db")).unwrap();
    for _ in 0..2 {
        let c = scan::scan(&lib, &source, &mut || {}).unwrap();
        assert_eq!(c.seen, 50);
    }
    assert_eq!(lib.timeline().unwrap().len(), 50);
    let mut seen = Vec::new();
    source
        .list(&mut |e| seen.push((e.size, e.modified)))
        .unwrap();
    let size = PICTURE.lock().unwrap().len() as u64;
    assert!(seen.iter().all(|(s, m)| *s == size && *m >= 1_777_593_600));

    // what works in the background: small pictures, People, the searches
    let th = Thumbnailer::build(&d.path().join("cache"));
    for f in &all {
        assert!(thumbs::large(&th, f).is_none() && !th.is_failed(f));
        assert!(matches!(glance::small(&th, f), Glance::Later));
        // (whoever looks for people or words makes room first)
        drop(thumbs::Room::new(50_000_000).for_photo(f));
        assert!(matches!(glance::whole(f), Glance::Later));
        // (Windows' own small picture: whoever keeps the files may have one, and it must not be made from the file)
        assert!(!matches!(only_online::picture(f, 512), Picture::Is(_)));
        assert!(only_online::taken(f).is_none());
    }
    // deleting is refused; another name and another folder are fine
    assert!(files::trash(&all[0], &root, &files::home_trash()).is_err());
    let now = files::rename(&root, "Bild 00.jpg", "Anders.jpg").unwrap();
    assert_eq!(
        files::move_to(&root, &now, "Neu", None).unwrap(),
        "Neu/Anders.jpg"
    );
    assert!(files::is_online_only(&root.join("Neu/Anders.jpg")));
    assert_eq!(
        files::move_to(&root, "Neu/Anders.jpg", "", Some("Bild 00.jpg")).unwrap(),
        "Bild 00.jpg"
    );
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(fetched(), [0u32; 0], "nobody asked for any");
    still(0);

    // somebody opens one: that one comes, whole, and no other
    let img = thumbs::decode(&all[1]).expect("it's fetched and shown");
    assert_eq!((img.width(), img.height()), (900, 600));
    assert_eq!(fetched(), [1]);
    still(1);
    // and now that it's here, it has its small picture, and the scan reads it
    assert!(thumbs::large(&th, &all[1]).is_some());
    scan::scan(&lib, &source, &mut || {}).unwrap();
    assert_eq!(fetched(), [1]);
    still(1);
    drop(cloud);
}
