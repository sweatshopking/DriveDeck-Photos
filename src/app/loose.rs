// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! A photo or video from anywhere, just looked at: "Open" under Add, "Open in Photos" in a file
//! manager, or a file given when Photos starts. It isn't in the library, and nothing about it is
//! kept, so the viewer offers only what a file on its own can have. One whose folder is in Photos
//! is opened there instead, also when it wasn't found yet.

use super::*;
use crate::engine::metadata::Metadata;
use crate::library::scan;

/// The account a file is in, and its path there.
type InLibrary = (String, String);

pub(super) struct Loose {
    pub file: PathBuf,
    /// The account it's in and its path there, for one in a folder of Photos that isn't shown there
    /// now: what's made of a private one has to be private too.
    of: Option<InLibrary>,
    /// As the viewer knows photos. Its number is 0, which no photo of the library has.
    pub item: Item,
}

/// Asks for one, and opens it.
pub(super) fn choose() {
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, Ordering::AcqRel) {
        return;
    }
    let title = tr!("Open a photo or video");
    std::thread::spawn(move || {
        let picked =
            crate::desktop::pick_photo(&title, &tr!("Photos and videos"), &tr!("All files"));
        OPEN.store(false, Ordering::Release);
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| match picked {
                Ok(Some(p)) => {
                    s.to_open = Some(crate::storage::real(&p));
                    open_asked(s, ui);
                }
                Ok(None) => {}
                Err(e) => {
                    crate::note!("File picker: {e}");
                    ui.set_note(tr!("The folder picker couldn't be opened.").into());
                    ui.set_note_undo(false);
                }
            });
        });
    });
}

/// Shows a file on its own.
pub(super) fn show(ui: &PhotosWindow, file: PathBuf, of: Option<InLibrary>) {
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let video = crate::engine::file_types::is_supported_video(&file);
        let about = scan::read(&file, video).unwrap_or_default();
        let on_disk = std::fs::metadata(&file).ok();
        // (the window has the shape of its picture, also before the first one plays)
        let small = if video {
            crate::engine::mpv::still(&file, 1280).ok()
        } else {
            None
        };
        let _ = w.upgrade_in_event_loop(move |_| {
            with(|s, ui| opened(s, ui, (file, of), video, &about, on_disk, small));
        });
    });
}

fn opened(
    s: &mut State,
    ui: &PhotosWindow,
    (file, of): (PathBuf, Option<InLibrary>),
    video: bool,
    about: &Metadata,
    on_disk: Option<std::fs::Metadata>,
    small: Option<RgbaImage>,
) {
    if ui.get_editing() {
        return;
    }
    if s.lot.is_some() {
        copies_page::looked(s, ui);
    }
    let (item, d) = described(&file, video, about, on_disk);
    s.viewing = None;
    s.view_gen += 1;
    let opened = s.view_gen;
    CURRENT.store(opened, Ordering::Relaxed);
    ui.set_viewed_id(0);
    ui.set_v_loose(true);
    ui.global::<P>().set_pointing(0);
    ui.set_light(false);
    ui.set_photo(match &small {
        Some(i) => Image::from_rgba8(pixels(i)),
        None => Image::default(),
    });
    let named = |n: Option<&std::ffi::OsStr>| n.unwrap_or_default().to_string_lossy().into_owned();
    ui.set_v_title(named(file.file_stem()).into());
    ui.set_v_file_name(named(file.file_name()).into());
    ui.set_v_file(
        file.parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into(),
    );
    ui.set_v_when(words::caps(&day_and_time(&item)).into());
    ui.set_v_where_kept(tr!("Not in your library").into());
    ui.set_v_far(false);
    ui.set_v_problem("".into());
    ui.set_v_fetched(-1.0);
    ui.set_v_need(0);
    ui.set_v_can_edit(!video && save::editable(&file));
    ui.set_v_edited(false);
    ui.set_v_moves(item.moves);
    ui.set_v_heart(false);
    ui.set_v_told_in(false);
    ui.set_v_own(false);
    ui.set_v_told(false);
    stacked::tell(s, ui, 0);
    marks::here(s, ui, 0);
    show_faces_here(s, ui, 0);
    ui.set_strip(ModelRc::default());
    s.loose = Some(Loose {
        file: file.clone(),
        of,
        item: item.clone(),
    });
    tell_about(s, ui, &item, &d);
    ui.set_viewing(true);
    ui.invoke_zoom_reset();
    crate::player::close(ui);
    let size = (ui.get_win_width(), ui.get_win_height());
    if video {
        if let Some(i) = small {
            std::thread::spawn(move || behind(&i, size, opened));
        }
        return crate::player::open(ui, file);
    }
    if ui.get_v_moves() {
        moves_by_itself(ui, opened);
    }
    read_photo(file.clone(), opened, 2560, shines(ui, &item));
    std::thread::spawn(move || {
        if let Some((img, _)) = thumbs::decode_with_colours(&file) {
            behind(&img.thumbnail(512, 512).into_rgba8(), size, opened);
        }
    });
}

/// What the viewer tells of it, read from the file alone.
fn described(
    file: &std::path::Path,
    video: bool,
    m: &Metadata,
    on_disk: Option<std::fs::Metadata>,
) -> (Item, Details) {
    let size = on_disk.as_ref().map_or(0, std::fs::Metadata::len);
    let changed = on_disk
        .and_then(|d| d.modified().ok())
        .map(|t| chrono::DateTime::<Local>::from(t).naive_local());
    let taken = m.taken.map(|t| t.naive_local()).or(m.taken_local);
    let secs = |t: chrono::NaiveDateTime| t.and_utc().timestamp();
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let at = crate::library::moment(&name, taken.map(secs), changed.map_or(0, secs));
    let item = Item {
        path: file.to_string_lossy().into_owned(),
        video,
        size,
        when: at.when,
        width: m.width,
        height: m.height,
        hdr: m.hdr,
        orientation: m.orientation,
        seconds: m.seconds,
        moves: m.moves,
        model: m.model.clone(),
        dated: at.dated,
        only_day: at.only_day,
        ..Item::default()
    };
    let d = Details {
        taken_text: None,
        latitude: m.latitude,
        longitude: m.longitude,
        make: m.make.clone(),
        model: m.model.clone(),
        lens: m.lens.clone(),
        f_number: m.f_number,
        exposure: m.exposure,
        iso: m.iso,
        focal_length: m.focal_length,
        width: m.width,
        height: m.height,
        size,
    };
    (item, d)
}

/// One in a folder that Photos shows, but that isn't there yet: the library takes it in now. If it
/// can't (its folder was left out, or it's in the private place), it's shown on its own.
pub(super) fn take_in(s: &State, ui: &PhotosWindow, file: PathBuf, account: String, rel: String) {
    let out = (s.skip.get(&account)).is_some_and(|k| sources::is_out(k, &rel));
    let known = crate::engine::file_types::is_supported_picture(&file)
        || crate::engine::file_types::is_supported_video(&file);
    let Some(root) = s.roots.get(&account).filter(|_| known && !out).cloned() else {
        return show(ui, file, Some((account, rel)));
    };
    std::thread::spawn(move || {
        let added = Library::open(&library_file())
            .map_err(|e| e.to_string())
            .and_then(|l| scan::add(&l, &account, &root.join(&rel), &rel));
        if let Err(e) = &added {
            crate::note!("adding {}: {e}", crate::log::own(&rel));
        }
        load_then(move |s, ui| match in_timeline(s, ui, &account, &rel) {
            Some(i) => super::open(s, ui, i),
            None => show(ui, file, Some((account, rel))),
        });
    });
}

/// Where one of the library's is in the timeline, which shows everything again if a search, an album,
/// or a folder leaves it out now.
pub(super) fn in_timeline(
    s: &mut State,
    ui: &PhotosWindow,
    account: &str,
    rel: &str,
) -> Option<usize> {
    let is = |s: &State, i: &Item| {
        let mut all = everywhere(s, i);
        all.any(|c| c.account == account && c.path == rel)
    };
    let at = s.items.iter().position(|i| is(s, i));
    // (the others are aside while the private place is open: it closes for them)
    if at.is_some() || !s.all.iter().chain(&s.private.aside).any(|i| is(s, i)) {
        return at;
    }
    (s.filter, s.album, s.person, s.only_here) = (None, None, None, false);
    from_the_top(s, ui);
    s.items.iter().position(|i| is(s, i))
}

/// The editor on it. Its original stays as it is: there's nowhere to say what it was before.
pub(super) fn edit(s: &State, ui: &PhotosWindow) {
    let Some(l) = &s.loose else { return };
    ui.set_editing(true);
    crate::editor::open(ui, l.file.clone(), ui.get_photo());
    ui.global::<E>().set_can_replace(false);
}

/// Saves what the editor did as a copy beside it, and shows that.
pub(super) fn save(s: &State, ui: &PhotosWindow, file: PathBuf, edit: Edit) {
    let opened = s.view_gen;
    let of = s.loose.as_ref().and_then(|l| l.of.clone());
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let done = carefully(|| -> Result<(PathBuf, Option<InLibrary>, String), String> {
            let made = save::finish(&file, &edit)?;
            let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
                return Err(tr!("This photo can't be read."));
            };
            let new = crate::storage::files::write_beside(
                dir,
                &name.to_string_lossy(),
                &made.bytes,
                made.ext,
            )
            .map_err(|e| changes::why(&e))?;
            let of = of.map(|(account, rel)| {
                let to = format!("{}{new}", folder_of(&rel));
                let l = Library::open(&library_file());
                let _ = l.and_then(|l| l.private_too(&account, &rel, &to));
                (account, to)
            });
            Ok((dir.join(new), of, lost(&made, true)))
        })
        .and_then(|d| d);
        let _ = w.upgrade_in_event_loop(move |_| {
            with(|s, ui| match done {
                _ if s.view_gen != opened => {}
                Err(why) => crate::editor::failed(ui, &why),
                Ok((new, of, lost)) => {
                    crate::editor::close(ui);
                    let name = new.file_name().unwrap_or_default().to_string_lossy();
                    let mut text = tr!("Saved as {}", name);
                    if !lost.is_empty() {
                        text = format!("{text}. {lost}");
                    }
                    ui.set_note(text.into());
                    ui.set_note_undo(false);
                    show(ui, new, of);
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_on_its_own_tells_what_is_in_it() {
        let day = chrono::NaiveDate::from_ymd_opt(2024, 9, 4).unwrap();
        let m = Metadata {
            taken_local: day.and_hms_opt(11, 20, 0),
            width: Some(4000),
            height: Some(3000),
            iso: Some(200),
            ..Metadata::default()
        };
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("a.jpg");
        std::fs::write(&file, b"12345").unwrap();
        let on_disk = std::fs::metadata(&file).ok();
        let (item, details) = described(&file, false, &m, on_disk.clone());
        assert_eq!((item.id, item.size, item.dated), (0, 5, true));
        assert_eq!(
            item.when,
            day.and_hms_opt(11, 20, 0).unwrap().and_utc().timestamp()
        );
        assert_eq!(
            (details.width, details.iso, details.size),
            (Some(4000), Some(200), 5)
        );
        // (without a date in it: when the file was last changed)
        let (item, _) = described(&file, false, &Metadata::default(), on_disk);
        assert!(!item.dated && item.when > item.size as i64);
        let (item, _) = described(&file, true, &Metadata::default(), None);
        assert_eq!((item.when, item.video), (0, true));
        // one of WhatsApp: the day in its name, and no time that nobody knows
        let file = d.path().join("VID-20210629-WA0000.mp4");
        let (item, _) = described(&file, true, &Metadata::default(), None);
        assert!(item.dated && item.only_day);
        let says = day_and_time(&item);
        assert!(says.contains("2021") && !says.contains('·'), "{says}");
        let says = day_and_time(&Item {
            only_day: false,
            ..item
        });
        assert!(says.contains(" · "), "{says}");
    }
}
