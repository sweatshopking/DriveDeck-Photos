// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Several photos changed in one go: turned, or given the same look; and named and numbered.

use super::*;
use crate::editor::Look;
use crate::engine::edit::{self, Filter};
use drivedeck_core::tr;

/// So many are shown as they'd be.
const SHOWN: usize = 5;
/// The looks, as the window numbers them: none, each one's light improved, the one that was copied,
/// and from here on the filters.
const FILTERS: i32 = 3;

static STOP: AtomicU64 = AtomicU64::new(0);

/// What's to become of each.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Plan {
    turns: u8,
    improve: bool,
    look: Look,
}

impl Plan {
    fn of(turns: i32, look: i32, copied: Option<Look>) -> Self {
        let filter = (look - FILTERS + 1).try_into().ok();
        let filter = filter.and_then(|i: usize| Filter::ALL.get(i)).copied();
        Plan {
            turns: turns.rem_euclid(4) as u8,
            improve: look == 1,
            look: match look {
                2 => copied.unwrap_or_default(),
                l if l >= FILTERS => Look {
                    filter: filter.unwrap_or_default(),
                    ..Look::default()
                },
                _ => Look::default(),
            },
        }
    }

    fn is_nothing(&self) -> bool {
        self.turns == 0 && !self.improve && self.look == Look::default()
    }

    /// `small`: the photo, as small as it may be.
    fn edit(&self, small: impl FnOnce() -> Option<RgbaImage>) -> Edit {
        Edit {
            turns: self.turns,
            light: match self.improve {
                true => small().map_or_else(Default::default, |p| edit::auto(&p)),
                false => self.look.light,
            },
            filter: self.look.filter,
            filter_less: self.look.filter_less,
            ..Edit::default()
        }
    }
}

fn plan(ui: &PhotosWindow) -> Plan {
    let b = ui.global::<B>();
    Plan::of(b.get_turns(), b.get_look(), crate::editor::copied())
}

pub(super) fn connect(ui: &PhotosWindow) {
    let b = ui.global::<B>();
    let names = Filter::ALL.iter().skip(1).map(|f| f.name().into());
    b.set_filters(ModelRc::new(VecModel::from_iter(names)));
    b.on_ask(|id| {
        with(|s, ui| ask(s, ui, i64::from(id)));
    });
    b.on_changed(|| {
        with(show_them);
    });
    b.on_save(|| {
        with(save);
    });
    b.on_stop(|| {
        STOP.fetch_add(1, Ordering::AcqRel);
    });
}

pub(super) fn can(path: &str) -> bool {
    !crate::engine::file_types::is_supported_video(std::path::Path::new(path))
        && save::editable(std::path::Path::new(path))
}

fn ask(s: &mut State, ui: &PhotosWindow, id: i64) {
    let ids = about(s, ui, id);
    ask_about(s, ui, &ids, 0);
}

/// `look`: the one that's picked at first.
pub(super) fn ask_about(s: &mut State, ui: &PhotosWindow, ids: &[i64], look: i32) {
    let those = those(&s.all, ids);
    let all = those.len();
    let fit: Vec<&&Item> = those.iter().filter(|i| can(&i.path)).collect();
    let aside = fit
        .iter()
        .filter(|i| !save::same_kind(std::path::Path::new(&i.path)))
        .count();
    if fit.is_empty() {
        ui.set_note(tr!("Photos can't edit these. Videos and GIFs stay as they are.").into());
        return ui.set_note_undo(false);
    }
    let mut text = Vec::new();
    if fit.len() < all {
        text.push(tr!(
            "Videos and GIFs stay as they are: {} of them.",
            words::grouped(all - fit.len())
        ));
    }
    if aside > 0 {
        text.push(tr!(
            "{} can't be saved in their place, like HEIC and RAW: an edited copy is made beside each.",
            words::photos(aside)
        ));
    }
    let b = ui.global::<B>();
    b.set_title(tr!("Edit {} together", words::photos(fit.len())).into());
    b.set_text(text.join(" ").into());
    b.set_only_copies(aside == fit.len());
    b.set_has_copied(crate::editor::copied().is_some());
    b.set_turns(0);
    b.set_look(look);
    s.asked_for = fit.iter().map(|i| i.id).collect();
    show_them(s, ui);
    b.set_open(true);
}

/// The first of them, as they'd be.
fn show_them(s: &mut State, ui: &PhotosWindow) {
    let plan = plan(ui);
    let pictures: Vec<Image> = s
        .asked_for
        .iter()
        .filter_map(|id| s.images.get(id)?.to_rgba8())
        .take(SHOWN)
        .filter_map(|p| RgbaImage::from_raw(p.width(), p.height(), p.as_bytes().to_vec()))
        .map(|p| {
            let most = p.width().max(p.height()).max(1);
            let to = |v: u32| (v * 240 / most).clamp(1, 240);
            let (w, h) = (to(p.width()), to(p.height()));
            let small = image::imageops::thumbnail(&p, w, h);
            let small = plan.edit(|| Some(small.clone())).apply(small);
            Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
                small.as_raw(),
                small.width(),
                small.height(),
            ))
        })
        .collect();
    let b = ui.global::<B>();
    b.set_pictures(ModelRc::new(VecModel::from(pictures)));
    b.set_ready(!plan.is_nothing());
}

/// Says how far it is, in the corner. Below 0: it's done.
fn far(part: f32) {
    let _ = slint::invoke_from_event_loop(move || {
        with(|_, ui| ui.global::<B>().set_done(part));
    });
}

fn save(s: &mut State, ui: &PhotosWindow) {
    let plan = plan(ui);
    if plan.is_nothing() {
        return;
    }
    ui.invoke_many_done();
    if still_busy(ui) {
        return;
    }
    let b = ui.global::<B>();
    let copies = b.get_copies();
    b.set_doing(tr!("Editing photos").into());
    b.set_done(0.0);
    let targets = targets(s);
    let run = STOP.fetch_add(1, Ordering::AcqRel) + 1;
    change(s, ui, move |lib| {
        // (and no more of them once the window is closed: nobody could stop it then)
        let on = || STOP.load(Ordering::Acquire) == run && !CLOSED.load(Ordering::Acquire);
        // (each takes about a second and a lot of memory: a few at a time)
        let most = std::thread::available_parallelism().map_or(1, |n| (n.get() / 4).clamp(1, 3));
        let done = edit_all(lib, &targets, &plan, copies, &originals(), most, &on, &far);
        far(-1.0);
        done
    });
}

#[allow(clippy::too_many_arguments)]
fn edit_all(
    lib: &Library,
    targets: &[Target],
    plan: &Plan,
    copies: bool,
    kept: &std::path::Path,
    most: usize,
    on: &(dyn Fn() -> bool + Sync),
    far: &dyn Fn(f32),
) -> changes::Outcome {
    let (mut done, mut problem, mut less) = (Vec::new(), None, false);
    let mut so_far = 0;
    for some in targets.chunks(most.max(1)) {
        if !on() {
            break;
        }
        let made: Vec<Result<Made, String>> = std::thread::scope(|t| {
            let all: Vec<_> = some
                .iter()
                .map(|x| t.spawn(move || carefully(|| one(x, plan)).flatten()))
                .collect();
            let bad = || Err(tr!("This photo can't be read."));
            all.into_iter()
                .map(|h| h.join().unwrap_or_else(|_| bad()))
                .collect()
        });
        for (t, made) in some.iter().zip(made) {
            so_far += 1;
            let (change, why) = match made {
                // (stopped: what's saved stays, and can be taken back)
                _ if !on() => break,
                Err(why) => (None, Some(why)),
                Ok((m, read)) => {
                    let place = !copies && save::same_kind(std::path::Path::new(&t.path));
                    let (c, why) = if place {
                        changes::save_over_read(lib, t.clone(), &m.bytes, kept, read)
                    } else {
                        changes::save_copy(lib, t.clone(), &m.bytes, m.ext)
                    };
                    less |= !c.is_empty() && (m.hdr_lost || m.depth_lost || m.video_lost);
                    (Some(c), why)
                }
            };
            done.extend(change.filter(|c| !c.is_empty()));
            if let Some(why) = why {
                problem.get_or_insert_with(|| format!("{}: {why}", name_in(&t.path)));
            }
            far(so_far as f32 / targets.len() as f32);
        }
    }
    if less {
        *SAID.lock().unwrap_or_else(|e| e.into_inner()) = tr!(
            "Some had HDR, 16 bits a colour, or a short video inside, which an edited photo can't keep. The originals still have it."
        );
    }
    (Change::Many(done), problem)
}

/// An edited photo, and what the photo's file was when it was made from it.
type Made = (save::Finished, Option<[u8; 32]>);

fn one(t: &Target, plan: &Plan) -> Result<Made, String> {
    let file = crate::online::here(&t.root.join(&t.path))?;
    let read = changes::content(&file);
    let small = || {
        let p = crate::engine::thumbs::decode(&file)?;
        Some(p.thumbnail(1280, 1280).into_rgba8())
    };
    Ok((save::finish(&file, &plan.edit(small))?, read))
}

/// A photo with what goes by the same name: a Live Photo's video, and its RAW.
pub(super) type Named = (Target, Vec<Target>);

/// What's asked about, the oldest first.
pub(super) fn by_date(s: &State) -> Vec<Named> {
    let live = live_of(s);
    let mut all = those(&s.all, &s.asked_for);
    all.sort_by(|a, b| a.when.cmp(&b.when).then_with(|| a.path.cmp(&b.path)));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for i in all {
        let Some(root) = s.roots.get(&i.account) else {
            continue;
        };
        let t = Target {
            account: i.account.clone(),
            root: root.clone(),
            path: i.path.clone(),
        };
        let more = [live.of(&t), stacked::other_half(s, i.id)];
        let more: Vec<Target> = more.into_iter().flatten().collect();
        if seen.insert((t.account.clone(), t.path.clone())) {
            seen.extend(more.iter().map(|t| (t.account.clone(), t.path.clone())));
            out.push((t, more));
        }
    }
    out
}

/// "Beach 07": as many figures as the last one needs.
fn numbered(name: &str, n: usize, all: usize) -> String {
    let wide = all.to_string().len();
    format!("{} {n:0wide$}", name.trim())
}

/// Names them all, with a number each. A name that something else has already is passed over.
pub(super) fn rename(lib: &Library, all: Vec<Named>, name: &str) -> changes::Outcome {
    let mut done: changes::Outcome = (Change::Moved(Vec::new()), None);
    if name.trim().is_empty() {
        return (done.0, Some(tr!("Type a name first.")));
    }
    let (count, mut n) = (all.len(), 0);
    for (t, more) in all {
        let whole: Vec<&Target> = std::iter::once(&t).chain(&more).collect();
        let free = (n + 1..n + 100_000)
            .find(|n| changes::may_be_called(lib, &whole, &numbered(name, *n, count)));
        let Some(free) = free else { break };
        n = free;
        done = both(done, one_named(lib, t, more, &numbered(name, n, count)));
        // (the same would be wrong with every one of them)
        if done.0.is_empty() && done.1.is_some() {
            break;
        }
    }
    done
}

/// Gives one a name, and then the same one to what belongs with it.
pub(super) fn one_named(
    lib: &Library,
    t: Target,
    more: Vec<Target>,
    name: &str,
) -> changes::Outcome {
    let done = changes::rename(lib, t, name);
    let now = match &done.0 {
        Change::Moved(v) => v.first().map(|m| m.0.path.clone()),
        Change::MovedOnline(_, v) => v.first().map(|m| m.0.path.clone()),
        _ => None,
    };
    let Some(now) = now else { return done };
    let now = name_in(&now).to_string();
    let stem = now.rsplit_once('.').map_or(now.as_str(), |n| n.0);
    more.into_iter()
        .fold(done, |done, t| both(done, changes::rename(lib, t, stem)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::scan;

    fn library(names: &[&str]) -> (tempfile::TempDir, Library, Vec<Target>) {
        let d = tempfile::tempdir().unwrap();
        let lib = Library::in_memory().unwrap();
        let all = names.iter().map(|n| {
            let file = d.path().join(n);
            image::RgbImage::from_fn(40, 20, |x, _| image::Rgb([x as u8 * 6, 90, 40]))
                .save(&file)
                .unwrap();
            scan::add(&lib, "a", &file, n).unwrap();
            Target {
                account: "a".into(),
                root: d.path().into(),
                path: n.to_string(),
            }
        });
        let all = all.collect();
        (d, lib, all)
    }

    #[test]
    fn a_plan_is_what_was_picked() {
        let copied = Look {
            filter: Filter::Noir,
            filter_less: 0.5,
            ..Look::default()
        };
        let p = |t, l| Plan::of(t, l, Some(copied));
        assert!(p(0, 0).is_nothing() && p(4, 0).is_nothing());
        assert_eq!(p(-1, 0).turns, 3);
        assert!(p(0, 1).improve);
        assert_eq!(p(0, 2).look, copied);
        assert_eq!(p(0, FILTERS).look.filter, Filter::Vivid);
        assert_eq!(p(0, FILTERS + 7).look.filter, Filter::Sepia);
        assert!(Plan::of(0, 2, None).is_nothing());
    }

    #[test]
    fn many_are_edited_and_come_back() {
        let (d, lib, all) = library(&["a.png", "b.png", "c.bmp", "d.jpg"]);
        let kept = d.path().join("kept");
        let was: Vec<_> = (all
            .iter()
            .map(|t| std::fs::read(d.path().join(&t.path)).unwrap()))
        .collect();
        let plan = Plan::of(1, FILTERS, None);
        let told = std::cell::RefCell::new(Vec::new());
        let say = |p| told.borrow_mut().push(p);
        let (c, why) = edit_all(&lib, &all, &plan, false, &kept, 3, &|| true, &say);
        assert_eq!((c.things(), why), (4, None));
        assert_eq!(*told.borrow(), [0.25, 0.5, 0.75, 1.0]);
        let size = |n: &str| image::image_dimensions(d.path().join(n)).unwrap();
        assert_eq!(
            (size("a.png"), size("b.png"), size("d.jpg")),
            ((20, 40), (20, 40), (20, 40))
        );
        // (a kind that isn't written: a copy beside it)
        assert_eq!(size("c.bmp"), (40, 20));
        let beside = || {
            let names = std::fs::read_dir(d.path()).unwrap();
            names
                .filter(|f| f.as_ref().unwrap().path().is_file())
                .count()
        };
        assert_eq!(beside(), 5);
        let (back, left) = changes::undo(&lib, c, &d.path().join("Trash"));
        assert!(back == 4 && left.is_none());
        for (t, was) in all.iter().zip(&was) {
            assert!(
                std::fs::read(d.path().join(&t.path)).unwrap() == *was,
                "{}",
                t.path
            );
            let id = lib.id_of("a", &t.path).unwrap().unwrap();
            assert_eq!(lib.original(id).unwrap(), None);
        }
        assert_eq!(beside(), 4);

        // stopped: nothing more is done
        let (c, _) = edit_all(&lib, &all, &plan, false, &kept, 2, &|| false, &|_| {});
        assert!(c.is_empty());
        // one that's gone doesn't stop the others; and one changed since isn't written over by Undo
        std::fs::remove_file(d.path().join("a.png")).unwrap();
        let (c, why) = edit_all(&lib, &all, &plan, false, &kept, 2, &|| true, &|_| {});
        assert_eq!(c.things(), 3);
        assert!(why.unwrap().starts_with("a.png: "));
        std::fs::write(d.path().join("b.png"), b"newer").unwrap();
        let (back, left) = changes::undo(&lib, c, &d.path().join("Trash"));
        let (left, _) = left.unwrap();
        assert!(back == 2 && left.is_empty());
        assert_eq!(std::fs::read(d.path().join("b.png")).unwrap(), b"newer");
        assert!(std::fs::read(d.path().join("d.jpg")).unwrap() == was[3]);
    }

    #[test]
    fn many_get_a_name_and_a_number() {
        let (d, lib, all) = library(&["x.png", "y.jpg", "y.bmp", "z.png", "Beach 2.png"]);
        let [x, y, raw, z, _] = &all[..] else {
            panic!()
        };
        let these = vec![
            (x.clone(), vec![]),
            (y.clone(), vec![raw.clone()]),
            (z.clone(), vec![]),
        ];
        assert!(rename(&lib, these.clone(), " ").1.is_some());
        let (c, why) = rename(&lib, these, " Beach ");
        assert_eq!(why, None);
        let names = || {
            let all = std::fs::read_dir(d.path()).unwrap();
            let mut all: Vec<String> = all
                .map(|f| f.unwrap().file_name().into_string().unwrap())
                .collect();
            all.sort();
            all
        };
        // (2 as a PNG is taken, which is no reason for a JPEG not to be it)
        assert_eq!(
            names(),
            [
                "Beach 1.png",
                "Beach 2.bmp",
                "Beach 2.jpg",
                "Beach 2.png",
                "Beach 3.png"
            ]
        );
        let (_, left) = changes::undo(&lib, c, &d.path().join("Trash"));
        assert!(left.is_none());
        assert_eq!(names(), ["Beach 2.png", "x.png", "y.bmp", "y.jpg", "z.png"]);
        assert_eq!(numbered("A", 7, 120), "A 007");
    }
}
