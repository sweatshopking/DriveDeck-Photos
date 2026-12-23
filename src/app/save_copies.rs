// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! "Save a copy": photos in another size or format, in a folder of your choice.

use super::*;
use crate::engine::file_types::is_supported_video;
use crate::engine::save::{How, finish_as};
use drivedeck_core::tr;

/// The longest side of each size offered; 0: as it is.
const SIZES: [u32; 4] = [0, 3840, 2048, 1280];

static STOP: AtomicU64 = AtomicU64::new(0);

pub(super) fn connect(ui: &PhotosWindow) {
    let w = ui.global::<W>();
    let st = crate::settings::load();
    w.set_png(st.copy_png);
    w.set_size(st.copy_size.min(3) as i32);
    w.set_place(!st.copy_no_place);
    w.set_folder(name_of(&folder()).into());
    w.on_ask(|id| {
        with(|s, ui| {
            // (of a stack: the one that's shown)
            s.asked_for = about(s, ui, i64::from(id));
            if s.asked_for.is_empty() {
                return;
            }
            let w = ui.global::<W>();
            w.set_title(
                match s.asked_for.len() {
                    1 => tr!("Save a copy"),
                    n => tr!("Save a copy of {}", words::photos(n)),
                }
                .into(),
            );
            w.set_error("".into());
            w.set_open(true);
        });
    });
    w.on_pick(|| {
        std::thread::spawn(|| {
            let picked = crate::desktop::pick_folder(&tr!("Where to save copies"));
            let _ = slint::invoke_from_event_loop(move || {
                with(|_, ui| {
                    let w = ui.global::<W>();
                    match picked {
                        Ok(Some(p)) => {
                            let mut st = crate::settings::load();
                            st.copy_folder = Some(p.to_string_lossy().into_owned());
                            crate::settings::save(&st);
                            w.set_folder(name_of(&p).into());
                            w.set_error("".into());
                        }
                        Ok(None) => {}
                        Err(e) => w.set_error(tr!("The folder picker didn't open: {}", e).into()),
                    }
                });
            });
        });
    });
    w.on_save(|| {
        with(save);
    });
    w.on_stop(|| {
        STOP.fetch_add(1, Ordering::AcqRel);
    });
}

fn folder() -> PathBuf {
    let home = || {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
    };
    crate::settings::load()
        .copy_folder
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(crate::desktop::downloads)
        .unwrap_or_else(home)
}

fn name_of(p: &std::path::Path) -> String {
    let name = p.file_name().unwrap_or(p.as_os_str());
    name.to_string_lossy().into_owned()
}

fn save(s: &mut State, ui: &PhotosWindow) {
    let w = ui.global::<W>();
    if w.get_done() >= 0.0 {
        return w.set_error(tr!("The last copies are still being saved. One moment.").into());
    }
    let mut st = crate::settings::load();
    st.copy_png = w.get_png();
    st.copy_size = w.get_size().clamp(0, 3) as u64;
    st.copy_no_place = !w.get_place();
    crate::settings::save(&st);
    let how = How {
        png: Some(w.get_png()),
        long: SIZES[st.copy_size as usize],
        place: w.get_place(),
    };
    let ids = std::mem::take(&mut s.asked_for);
    let files: Vec<PathBuf> = super::those(&s.all, &ids)
        .into_iter()
        .filter_map(|i| Some(s.roots.get(&i.account)?.join(&i.path)))
        .collect();
    let to = folder();
    ui.invoke_copies_done();
    w.set_done(0.0);
    let run = STOP.fetch_add(1, Ordering::AcqRel) + 1;
    std::thread::spawn(move || {
        let on = || STOP.load(Ordering::Acquire) == run;
        let (mut made, mut problem, mut hdr_lost) = (0, None, false);
        for (n, f) in files.iter().enumerate() {
            if !on() {
                break;
            }
            // (one that's only online is fetched first; a new list, or a stop, waits for it)
            let saved = crate::online::here(f)
                .and_then(|from| carefully(|| one(&from, &to, &how)).flatten());
            match saved {
                Ok(lost) => {
                    made += 1;
                    hdr_lost |= lost;
                }
                Err(e) => problem = Some(format!("{}: {e}", name_of(f))),
            }
            let far = (n + 1) as f32 / files.len() as f32;
            let _ = slint::invoke_from_event_loop(move || {
                with(|_, ui| ui.global::<W>().set_done(far));
            });
        }
        let folder = name_of(&to);
        let mut text = match made {
            0 => tr!("Nothing was saved"),
            n => tr!(
                "{} copy saved in “{}”" | "{} copies saved in “{}”" % n,
                words::grouped(n),
                folder
            ),
        };
        if hdr_lost {
            let more =
                tr!("The copies of HDR photos aren't HDR any more; the originals still are.");
            text = format!("{text}. {more}");
        }
        if let Some(p) = problem {
            text = format!("{text}. {p}");
        }
        let _ = slint::invoke_from_event_loop(move || {
            with(|_, ui| {
                ui.global::<W>().set_done(-1.0);
                ui.set_note(text.into());
                ui.set_note_undo(false);
            });
        });
    });
}

/// Says whether its HDR was lost. (A video goes as it is.)
fn one(from: &std::path::Path, to: &std::path::Path, how: &How) -> Result<bool, String> {
    use std::io::Write;
    let stem = from.file_stem().unwrap_or_default().to_string_lossy();
    if is_supported_video(from) {
        let ext = from.extension().unwrap_or_default().to_string_lossy();
        let (mut out, name) = new_file(to, &stem, &ext)?;
        let copied = std::fs::File::open(from).and_then(|mut f| std::io::copy(&mut f, &mut out));
        return copied.map(|_| false).map_err(|e| {
            let _ = std::fs::remove_file(name);
            e.to_string()
        });
    }
    let done = finish_as(from, &Default::default(), how)?;
    let (mut out, name) = new_file(to, &stem, done.ext)?;
    out.write_all(&done.bytes).map_err(|e| {
        let _ = std::fs::remove_file(name);
        e.to_string()
    })?;
    Ok(done.hdr_lost)
}

/// A file that wasn't there: "IMG_1.jpg", else "IMG_1 (2).jpg" and on.
fn new_file(
    dir: &std::path::Path,
    stem: &str,
    ext: &str,
) -> Result<(std::fs::File, PathBuf), String> {
    for n in 1..10_000 {
        let name = match n {
            1 => format!("{stem}.{ext}"),
            n => format!("{stem} ({n}).{ext}"),
        };
        let at = dir.join(name);
        match std::fs::File::create_new(&at) {
            Ok(f) => return Ok((f, at)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(tr!("There are too many files with that name."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_never_replace_anything() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("a.png"), d.path().join("to"));
        std::fs::create_dir(&to).unwrap();
        image::DynamicImage::new_rgb8(400, 200).save(&from).unwrap();
        let how = How {
            png: Some(false),
            long: 100,
            place: false,
        };
        one(&from, &to, &how).unwrap();
        one(&from, &to, &how).unwrap();
        for n in ["a.jpg", "a (2).jpg"] {
            assert_eq!(image::image_dimensions(to.join(n)).unwrap(), (100, 50));
        }
        // (never made bigger; a video as it is)
        let big = How {
            long: 9000,
            png: Some(true),
            ..how
        };
        one(&from, &to, &big).unwrap();
        assert_eq!(
            image::image_dimensions(to.join("a.png")).unwrap(),
            (400, 200)
        );
        std::fs::write(d.path().join("v.mp4"), b"film").unwrap();
        one(&d.path().join("v.mp4"), &to, &how).unwrap();
        assert_eq!(std::fs::read(to.join("v.mp4")).unwrap(), b"film");
        assert!(one(&d.path().join("gone.jpg"), &to, &how).is_err());
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 4);
    }
}
