// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window: the timeline from the library, thumbnails made in the background, the glass's
//! blurred backdrop, selection. Everything here runs on the window's thread except the workers.

use crate::changes::{self, Change, Target};
use crate::clipboard::{Clipboard, Content, Later, Went};
use crate::settings::Background;
use crate::storage::files::{self, Trashed};
use crate::storage::sources::{self, Source};
use crate::words;
use drivedeck_core::tr;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use chrono::{Datelike, Local, NaiveDate, TimeZone, Utc};
use image::{RgbaImage, imageops};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::engine::edit::Edit;
use crate::engine::faces::Kind;
use crate::engine::save;
use crate::engine::thumbnailify::Thumbnailer;
use crate::engine::thumbs;
use crate::history::Spot;
use crate::layout::{self, Layout};
use crate::library::cloud::{self, Far};
use crate::library::people::Person;
use crate::library::yours::{self, Album, Rule};
use crate::library::{Details, Item, Library};
use crate::memories::{Memory, What};
use crate::need;
use crate::people::{self, News};

slint::include_modules!();

/// Thumbnails asked for, newest first: what you scrolled to is made before what you scrolled past.
type Queue = Arc<(Mutex<Vec<(i64, PathBuf)>>, Condvar)>;

/// The opening of the viewer that is on screen, for threads that wait before they ask the internet.
static CURRENT: AtomicU64 = AtomicU64::new(0);

/// Exact places may be asked for: a question still waiting isn't asked once this is off.
static EXACT: AtomicBool = AtomicBool::new(false);

/// Changes to files being made just now. Closing the window waits for them.
static WORKING: AtomicU64 = AtomicU64::new(0);

/// One of them, until it's dropped (also when it goes wrong).
struct Working;

impl Working {
    fn new() -> Self {
        WORKING.fetch_add(1, Ordering::AcqRel);
        people::HOLD.fetch_add(1, Ordering::SeqCst);
        Working
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        people::HOLD.fetch_sub(1, Ordering::SeqCst);
        WORKING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Files over the window, one event for each: they're taken together once no more come.
fn dropping(file: Option<PathBuf>, over: bool) {
    thread_local! {
        static GOT: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    }
    if let Some(f) = file {
        let first = GOT.with_borrow_mut(|g| {
            g.push(f);
            g.len() == 1
        });
        if first {
            slint::Timer::single_shot(std::time::Duration::from_millis(150), || {
                add_photos::begin(GOT.take(), None);
            });
        }
    }
    let _ = slint::invoke_from_event_loop(move || {
        with(|_, ui| ui.global::<N>().set_over(over));
    });
}

/// Locations being saved, or waiting for it.
static PLACING: AtomicU64 = AtomicU64::new(0);

/// The window is closed: what takes long stops after the files it's at.
static CLOSED: AtomicBool = AtomicBool::new(false);

/// Changes to files one after the other, in the order they were asked for.
struct Turns(Mutex<(u64, u64)>, Condvar);
static TURNS: Turns = Turns(Mutex::new((0, 0)), Condvar::new());

/// A place in that line. The next one comes when it's dropped.
struct Turn(u64);

impl Turn {
    fn take() -> Self {
        let mut t = TURNS.0.lock().unwrap_or_else(|e| e.into_inner());
        t.0 += 1;
        Turn(t.0 - 1)
    }

    fn wait(&self) {
        let mut t = TURNS.0.lock().unwrap_or_else(|e| e.into_inner());
        while t.1 != self.0 {
            t = TURNS.1.wait(t).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // (given up before it came: the ones before it go first all the same)
        self.wait();
        TURNS.0.lock().unwrap_or_else(|e| e.into_inner()).1 += 1;
        TURNS.1.notify_all();
    }
}

/// A change is being made already: says that this one has to wait, instead of doing nothing.
fn still_busy(ui: &PhotosWindow) -> bool {
    if !ui.get_busy() {
        return false;
    }
    let text = tr!("The last change is still being saved. Try again in a moment.");
    if ui.get_ask() == 0 {
        ui.set_note(text.into());
        ui.set_note_undo(false);
    } else {
        ui.set_ask_error(text.into());
    }
    true
}

/// Does something that may trip over a damaged file, and says so instead of never coming back.
fn carefully<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .map_err(|_| tr!("Something went wrong with that file. Nothing more was done."))
}

/// Small copies for the glass backdrop (it's drawn at a quarter size and blurred).
const SMALL: u32 = 64;
/// How far past the screen tiles are kept made (one screen above and below).
const AHEAD: f32 = 1000.0;

/// One folder in the Folders view.
struct FolderEntry {
    account: String,
    /// Its path inside the account, ending in `/` ("" = the account's top).
    prefix: String,
    name: String,
    photos: u64,
    videos: u64,
    /// Its newest pictures, for the stack.
    samples: Vec<i64>,
    /// The photos directly in the folder being browsed (not in a subfolder).
    here: bool,
}

/// Account, prefix, and whether it's only the photos in the folder itself.
type FolderKey = (String, String, bool);

impl FolderEntry {
    fn key(&self) -> FolderKey {
        (self.account.clone(), self.prefix.clone(), self.here)
    }
}

/// A deleted photo or video. Its number is below zero: it isn't in the library.
#[derive(Clone)]
struct Binned {
    id: i64,
    account: String,
    root: PathBuf,
    /// Where it was, in its account's folder.
    path: String,
    lies: Lies,
    when: Option<chrono::NaiveDateTime>,
}

/// Where a deleted one is now.
#[derive(Clone)]
enum Lies {
    /// In this PC's trash.
    Here(Trashed),
    /// In OneDrive's recycle bin; a folder says what's in it. And the picture there is of it.
    Online(Far, Option<cloud::Inside>, Option<PathBuf>),
}

mod add_photos;
mod albums;
mod connect;
mod content_page;
mod copies_page;
mod keep_here;
mod loose;
mod many;
mod map_page;
mod marks;
#[cfg(test)]
mod pretend;
mod print_page;
mod private_place;
mod reading_page;
mod ribbon;
mod save_copies;
mod sky_page;
mod slideshow;
mod stacked;
mod tidy;
mod updates;

struct State {
    /// A file that's looked at without being in Photos.
    loose: Option<loose::Loose>,
    /// The photos the print window is about.
    to_print: Vec<PathBuf>,
    keep: Option<keep_here::Plan>,
    /// Where photos were added the last time.
    added_to: Option<(String, String)>,
    /// What a question on screen is about, and the changes that can be taken back, latest last.
    asked_for: Vec<i64>,
    /// What a link is being made for, and the links once they're there.
    share: Vec<crate::share::Spot>,
    links: Vec<String>,
    /// The places offered for photos that don't say where they were taken.
    offered: Vec<crate::places::Town>,
    done: Vec<Change>,
    /// The Duplicates page; and the lot of it that's being looked at in the viewer.
    copies: copies_page::Page,
    /// The page for tidying up, and what of it leaves the timeline.
    tidy: tidy::Page,
    hidden: tidy::Hidden,
    skies: sky_page::Page,
    lot: Option<HashSet<i64>>,
    /// The videos of Live Photos, by their photo: they aren't shown apart.
    live: HashMap<i64, Item>,
    stacks: stacked::Stacks,
    show: slideshow::Show,
    atlas: map_page::Atlas,
    private: private_place::Private,
    content: content_page::Content,
    reading: reading_page::Reading,
    page: albums::Page,
    /// Stars and tags; and the filter: with as many stars or more (0: any).
    marks: crate::library::marks::Marks,
    stars: u8,
    /// One category (`marks`); 0: any.
    category: u8,
    /// Every item, newest first; `items` is what the timeline shows (all, or one folder's).
    all: Vec<Item>,
    /// Those that are the same as one of these, in another account (library/twins.rs).
    doubles: HashMap<i64, Vec<Item>>,
    items: Vec<Item>,
    view: i32,
    filter: Option<(String, String)>,
    /// Not the folders inside that one.
    only_here: bool,
    /// People is on; everyone found; whose photos are being looked at; the People page's tiles and
    /// those in the opened photo, by the number of their group.
    people_on: bool,
    people: Vec<Person>,
    person: Option<i64>,
    faces: Vec<i64>,
    faces_here: Vec<i64>,
    /// Some of their pictures aren't there yet.
    faces_wait: bool,
    /// The photos that are shown at all: not in an account or folder that's left out.
    shown: HashSet<i64>,
    hidden_too: bool,
    /// The album being looked at (0 = the favourites), all of them, and the favourites.
    album: Option<i64>,
    albums: Vec<Album>,
    hearts: HashSet<i64>,
    /// The Albums page: the favourites first.
    shelves: Vec<FolderEntry>,
    /// A photo or folder Photos was started with, until it's found.
    to_open: Option<PathBuf>,
    /// The Recycle bin page: what this PC's trash has of the folders in Photos, and how many more
    /// there are than it shows.
    bin: Vec<Binned>,
    /// The page of them, how far it's scrolled, how much of it is seen and how many go in a row, and
    /// whose pictures are near the screen: only those are held.
    bin_page: Rc<VecModel<Folder>>,
    bin_screen: (f32, f32, usize),
    bin_near: HashSet<i64>,
    /// The sources that are on OneDrive: a folder added by hand may not be.
    synced: HashSet<String>,
    /// Moments as every photo (0), or stacks for the months (1) or years (2).
    scale: i32,
    groups: Vec<FolderEntry>,
    /// The filter: 0 everything, 1 photos, 2 videos; and one account or folder.
    kind: i32,
    only: Option<String>,
    /// What's typed in the search box, and what each item can be found by (made at the first search).
    query: String,
    texts: HashMap<i64, String>,
    /// The town each photo was taken in, for the heading.
    towns: HashMap<i64, String>,
    /// The folder being browsed: (account, prefix); account None = the list of accounts.
    browse: (Option<String>, String),
    /// The folder whose own photos the timeline's items are, on the Folders page (None: they're
    /// Moments'), the room left above them for its subfolders, and where Moments was then.
    items_of: Option<(String, String)>,
    room_above: f32,
    moments_at: f32,
    folders: Vec<FolderEntry>,
    /// Folders picked to be left out together, where a Shift+click starts from, and what to put
    /// back when leaving out is undone: only while its note is still the one that shows.
    folder_picks: HashSet<FolderKey>,
    folder_last: Option<FolderKey>,
    folders_before: Option<(String, [crate::settings::Settings; 2])>,
    names: HashMap<String, String>,
    roots: HashMap<String, PathBuf>,
    layout: Layout,
    width: f32,
    scroll: f32,
    selected: HashSet<i64>,
    /// Where a Shift+click starts from: the last one picked by itself.
    picked_last: Option<i64>,
    images: HashMap<i64, Image>,
    small: HashMap<i64, Arc<RgbaImage>>,
    asked: HashSet<i64>,
    queue: Queue,
    /// Month key (year * 12 + month0) of each day label, and per month: (photos, videos, first item).
    months: Vec<(i32, u64, u64, usize)>,
    /// On this day, in earlier years; whether they're from the very day; which day that was for;
    /// and whether they're shown above the timeline.
    memories: Vec<Memory>,
    /// A number for each time they're looked for, and whether that's going on just now.
    memories_gen: u64,
    /// When it was last looked whether there's something to share.
    shared: std::time::Instant,
    memories_busy: bool,
    /// The one that's open: its photos, and what it's called.
    memory_open: std::rc::Rc<crate::history::Opened>,
    /// Where each photo was taken, and what that's called in full.
    placed: HashMap<i64, Placed>,
    memory_items: HashMap<i64, Item>,
    memories_exact: bool,
    today: NaiveDate,
    memories_on: bool,
    scanning: bool,
    /// The library was read at least once.
    loaded: bool,
    /// What's left out of each account or folder.
    skip: HashMap<String, Vec<String>>,
    /// The item open in the viewer (an index into items), and a number that changes with each
    /// opening, so a slow decode of the previous photo never lands on the next.
    viewing: Option<usize>,
    /// Where the person has been, for back and forward.
    history: crate::history::History,
    /// When another photo was last gone to.
    stepped: Option<std::time::Instant>,
    /// The library's background (kept in the settings file).
    ground: Background,
    /// How tall the timeline's rows aim to be: its zoom.
    row: f32,
    /// The blur behind the window, once there is a window. None: this desktop has none.
    blur: Option<crate::blur::Blur>,
    clipboard: Option<Clipboard>,
    wheel: Wheel,
    /// Nothing blurs now, but KDE's own blur could be switched on.
    blur_possible: bool,
    view_gen: u64,
    /// Maps are on (off until asked for), and where the viewed photo was taken.
    maps: bool,
    place: Option<(f64, f64)>,
    /// Which of `MAP_KM` the little map shows.
    map_step: usize,
    /// How close its streets are, as OpenStreetMap counts.
    street_zoom: u32,
    /// The exact place of an opened photo is looked up (off until asked for).
    exact: bool,
}

impl State {
    /// As it is when Photos opens. `to_open`: what it was opened with.
    fn new(to_open: Option<PathBuf>, queue: Queue) -> Self {
        State {
            to_open,
            asked_for: Vec::new(),
            share: Vec::new(),
            links: Vec::new(),
            offered: Vec::new(),
            done: Vec::new(),
            copies: copies_page::Page::default(),
            tidy: tidy::Page::default(),
            hidden: tidy::Hidden::load(),
            skies: sky_page::Page::default(),
            keep: None,
            added_to: None,
            lot: None,
            live: HashMap::new(),
            show: slideshow::Show::default(),
            atlas: map_page::Atlas::default(),
            private: private_place::Private::default(),
            content: content_page::Content::new(crate::settings::load().content),
            reading: reading_page::Reading::new(crate::settings::load().reading),
            page: albums::Page::new(crate::settings::load().album_order as u8),
            marks: Default::default(),
            stars: 0,
            category: 0,
            stacks: stacked::Stacks::new(!crate::settings::load().no_stacks),
            all: Vec::new(),
            doubles: HashMap::new(),
            items: Vec::new(),
            view: 0,
            filter: None,
            only_here: false,
            people_on: crate::settings::load().people,
            people: Vec::new(),
            person: None,
            faces: Vec::new(),
            faces_here: Vec::new(),
            faces_wait: false,
            shown: HashSet::new(),
            hidden_too: false,
            album: None,
            albums: Vec::new(),
            hearts: HashSet::new(),
            shelves: Vec::new(),
            bin: Vec::new(),
            bin_page: Rc::default(),
            bin_screen: (0.0, 1000.0, 5),
            bin_near: HashSet::new(),
            synced: HashSet::new(),
            scale: 0,
            groups: Vec::new(),
            kind: 0,
            only: None,
            query: String::new(),
            texts: HashMap::new(),
            towns: HashMap::new(),
            browse: (None, String::new()),
            folder_picks: HashSet::new(),
            items_of: None,
            room_above: 0.0,
            moments_at: 0.0,
            folder_last: None,
            folders_before: None,
            folders: Vec::new(),
            names: HashMap::new(),
            roots: HashMap::new(),
            skip: HashMap::new(),
            layout: Layout::default(),
            width: 0.0,
            scroll: 0.0,
            selected: HashSet::new(),
            picked_last: None,
            images: HashMap::new(),
            small: HashMap::new(),
            asked: HashSet::new(),
            loose: None,
            to_print: Vec::new(),
            queue,
            months: Vec::new(),
            memories: Vec::new(),
            memory_open: Default::default(),
            memories_gen: 0,
            shared: std::time::Instant::now(),
            memories_busy: false,
            placed: HashMap::new(),
            memory_items: HashMap::new(),
            memories_exact: false,
            today: Local::now().date_naive(),
            memories_on: memories_wanted(),
            scanning: false,
            loaded: false,
            viewing: None,
            history: Default::default(),
            stepped: None,
            // (checks: DDP_GLASS=glass, glow or dark overrides the setting without touching it)
            ground: std::env::var("DDP_GLASS")
                .ok()
                .and_then(|v| Background::parse(&v))
                .unwrap_or_else(|| crate::settings::load().background),
            row: row_height(crate::settings::load().row.unwrap_or(layout::TARGET)),
            blur: None,
            clipboard: None,
            wheel: Wheel::default(),
            blur_possible: false,
            view_gen: 0,
            maps: crate::settings::load().maps,
            place: None,
            map_step: 1,
            street_zoom: STREET_ZOOM,
            exact: crate::settings::load().exact_places,
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static WINDOW: RefCell<Option<slint::Weak<PhotosWindow>>> = const { RefCell::new(None) };
}

#[cfg_attr(feature = "shots", track_caller)]
fn with<R>(f: impl FnOnce(&mut State, &PhotosWindow) -> R) -> Option<R> {
    #[cfg(feature = "shots")]
    let _watch = Watch(std::time::Instant::now(), std::panic::Location::caller());
    let w = WINDOW.with(|w| w.borrow().as_ref().and_then(|w| w.upgrade()))?;
    STATE.with(|s| {
        s.borrow_mut().as_mut().map(|s| {
            let from = spot(s, &w);
            let out = f(s, &w);
            let to = spot(s, &w);
            s.history.moved(from, &to);
            out
        })
    })
}

/// For checks: says what kept the window's thread for longer than a frame may take.
#[cfg(feature = "shots")]
struct Watch(std::time::Instant, &'static std::panic::Location<'static>);

#[cfg(feature = "shots")]
impl Drop for Watch {
    fn drop(&mut self) {
        let ms = self.0.elapsed().as_secs_f64() * 1000.0;
        if ms > 4.0 {
            eprintln!("SLOW {ms:.1} ms, app.rs line {}", self.1.line());
        }
    }
}

/// Where the app is now.
fn spot(s: &State, ui: &PhotosWindow) -> Spot {
    Spot {
        view: s.view,
        scale: s.scale,
        kind: s.kind,
        stars: s.stars,
        category: s.category,
        inside: s.page.inside,
        only: s.only.clone(),
        query: s.query.clone(),
        filter: s.filter.clone(),
        only_here: s.only_here,
        album: s.album,
        memory: (s.album == Some(ON_THIS_DAY)).then(|| s.memory_open.clone()),
        person: s.person,
        browse: s.browse.clone(),
        photo: s.viewing.and_then(|i| s.items.get(i)).map(|i| i.id),
        scroll: s.scroll,
        stacks: ui.get_stacks_y(),
    }
}

/// The mouse's back and forward buttons, and Alt with the arrows. Back first closes what's open on
/// top: a menu, a question, Options, the editor (which asks when there's something to lose).
fn travel(ui: &PhotosWindow, back: bool) {
    if ui.invoke_close_top(back) {
        return;
    }
    if ui.get_editing() {
        if back {
            let e = ui.global::<E>();
            if e.get_leaving() {
                e.set_leaving(false);
            } else {
                e.invoke_leave();
            }
        }
        return;
    }
    if back && ui.get_viewing() {
        return ui.invoke_back();
    }
    let w = WINDOW.with(|w| w.borrow().clone());
    let Some(ui) = w.and_then(|w| w.upgrade()) else {
        return;
    };
    // (not through `with`: this isn't a step of its own)
    STATE.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            let now = spot(s, &ui);
            let mut h = std::mem::take(&mut s.history);
            let to = h.go(back, now, |t| {
                t.filter
                    .as_ref()
                    .is_none_or(|(a, _)| s.roots.contains_key(a))
                    && (t.album != Some(ON_PRIVATE) || s.private.open)
                    && (s.people_on || !t.memory.as_ref().is_some_and(|m| m.person))
                    && t.album
                        .is_none_or(|a| a <= 0 || s.albums.iter().any(|x| x.id == a))
                    && t.person.is_none_or(|p| s.people.iter().any(|x| x.id == p))
            });
            s.history = h;
            if let Some(t) = to {
                return_to(s, &ui, t);
            }
        }
    });
}

/// Shows a place as it was left.
fn return_to(s: &mut State, ui: &PhotosWindow, t: Spot) {
    ui.global::<C>().set_on(false);
    (s.viewing, s.loose) = (None, None);
    s.view_gen += 1;
    CURRENT.store(s.view_gen, Ordering::Relaxed);
    ui.set_viewing(false);
    ui.set_light(false);
    crate::player::close(ui);
    ui.set_search_text(t.query.as_str().into());
    // (the place in what Moments showed until now is no place in another list)
    let same = s.query == t.query
        && s.filter == t.filter
        && s.only_here == t.only_here
        && s.only == t.only
        && (s.album, s.person) == (t.album, t.person)
        && (s.kind, s.stars, s.scale) == (t.kind, t.stars, t.scale)
        && s.category == t.category;
    let from_moments = s.items_of.is_none();
    s.view = t.view;
    s.scale = t.scale;
    s.kind = t.kind;
    s.stars = t.stars;
    s.category = t.category;
    s.page.inside = t.inside;
    s.page.changing = None;
    s.only = t.only;
    s.query = t.query;
    s.filter = t.filter;
    s.only_here = t.only_here;
    s.album = t.album;
    if let Some(m) = t.memory {
        s.memory_open = m;
    }
    s.person = t.person;
    s.browse = t.browse;
    if s.view == 2 {
        folders(s, ui);
    }
    apply_filter(s);
    if !same && (from_moments || s.items_of.is_some()) {
        s.moments_at = 0.0;
    }
    albums::shelves(s);
    if s.view == 4 {
        look_in_bin(s);
    }
    if s.view == 5 {
        map_page::look(s);
    }
    s.scroll = t.scroll.clamp(0.0, most_scroll(s, ui));
    show(s, ui);
    ui.set_scroll_y(-s.scroll);
    ui.set_stacks_y(t.stacks);
    if let Some(i) = t
        .photo
        .and_then(|id| s.items.iter().position(|i| i.id == id))
    {
        open(s, ui, i);
    }
}

/// Back from the photo to the page it was opened from. (Never through the window from inside `with`:
/// that would ask for the state a second time.)
fn leave_photo(s: &mut State, ui: &PhotosWindow) {
    if s.lot.is_some() {
        copies_page::looked(s, ui);
    } else if let Some(i) = s.viewing {
        come_back_to(s, ui, i);
    }
    (s.viewing, s.loose) = (None, None);
    ui.global::<P>().set_pointing(0);
    s.view_gen += 1;
    CURRENT.store(s.view_gen, Ordering::Relaxed);
    ui.set_viewing(false);
    ui.set_light(false);
    crate::player::close(ui);
}

#[cfg(not(test))]
fn library_file() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/library.db")
}

/// (A test never opens the library of whoever runs it: that would bring it up to a version the
/// Photos they use can't read.)
#[cfg(test)]
fn library_file() -> PathBuf {
    static DIR: std::sync::LazyLock<tempfile::TempDir> =
        std::sync::LazyLock::new(|| tempfile::tempdir().unwrap());
    DIR.path().join("library.db")
}

/// The library, for a quick look from the window's thread: opened once and kept.
fn quick<R>(f: impl FnOnce(&Library) -> rusqlite::Result<R>) -> Option<R> {
    thread_local!(static LIB: RefCell<Option<Library>> = const { RefCell::new(None) });
    LIB.with(|l| {
        let mut l = l.borrow_mut();
        if l.is_none() {
            *l = Library::open(&library_file()).ok();
        }
        f(l.as_ref()?).ok()
    })
}

/// `Item::when` as the clock showed it where the photo was taken.
fn local_time(ts: i64) -> chrono::DateTime<Utc> {
    Utc.timestamp_opt(ts, 0).single().unwrap_or_else(Utc::now)
}

/// "Tue 29 Jun 2021 · 14:03", without the time where only the day is known.
fn day_and_time(i: &Item) -> String {
    let when = local_time(i.when);
    let day = words::day_named(&when, true);
    if i.only_day {
        return day;
    }
    format!("{day} · {}", words::time(&when))
}

fn day_key(ts: i64) -> i64 {
    let d = local_time(ts);
    i64::from(d.year()) * 400 + i64::from(d.ordinal())
}

fn month_key(ts: i64) -> i32 {
    let d = local_time(ts);
    d.year() * 12 + d.month0() as i32
}

/// The app's name to the desktop, as its menu entry is called.
const APP_ID: &str = "drivedeck-photos";

/// Opens the window; `asked`: a photo or a folder to show at once.
pub fn run(asked: Option<PathBuf>) -> Result<(), slint::PlatformError> {
    let broken = crate::settings::keep_broken().map(|(f, offline)| {
        let said = tr!(
            "Your settings couldn't be read, so Photos starts fresh. The old ones are in {}",
            f.display()
        );
        if !offline {
            return said;
        }
        let stays =
            tr!("Photos stays offline, in case you wanted that: you can change it in Options.");
        format!("{said}. {stays}")
    });
    let yours_renewed = yours::check(&library_file());
    let (_, renewed) = Library::open_or_renew(&library_file());
    if yours_renewed || renewed {
        crate::note!("damaged, and made again: yours {yours_renewed}, the library {renewed}");
    }
    let start_note = broken.or_else(|| {
        yours_renewed.then(|| {
            tr!("Your albums and favourites were damaged, so they're as they were a day or so ago. Your photos are fine.")
        })
    });
    let start_note = start_note.or_else(|| {
        renewed.then(|| {
            tr!("The list of your photos was damaged, so it's being made again. Your photos are fine.")
        })
    });
    let accounts = sources::current();
    // (before there's a window: a picture is only ever taken of the made-up library)
    #[cfg(feature = "shots")]
    let shot = {
        let roots: Vec<PathBuf> = accounts.iter().map(|a| a.root.clone()).collect();
        crate::shot::from_env(&roots)
            .map_err(|e| slint::PlatformError::Other(tr!("No picture taken: {}", e)))?
    };
    let ui = PhotosWindow::new()?;
    words::window();
    // (once there is a window: before, there is nothing to tell it to)
    if let Err(e) = slint::set_xdg_app_id(APP_ID) {
        crate::note!("The window goes without its name: {e}");
    }
    // (as it was left; pictures for checks are always the same size)
    let left = if cfg!(feature = "shots") {
        Some((1600.0, 1000.0, false))
    } else {
        crate::settings::load().window
    };
    if let Some((w, h, full)) = left {
        let size = slint::LogicalSize::new(w.clamp(900.0, 8000.0), h.clamp(600.0, 8000.0));
        ui.window().set_size(size);
        ui.window().set_maximized(full);
    }
    #[cfg(windows)]
    fits_the_screen(&ui, left.map_or((1280.0, 800.0), |l| (l.0, l.1)));
    let w = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(ui) = w.upgrade() {
            let (win, mut st) = (ui.window(), crate::settings::load());
            let size = win.size().to_logical(win.scale_factor());
            // (filling the screen: the size it goes back to is the one from before)
            let before = st.window.map_or((1280.0, 800.0), |b| (b.0, b.1));
            let full = win.is_maximized() || win.is_fullscreen();
            let (wide, tall) = if full {
                before
            } else {
                (size.width, size.height)
            };
            st.window = Some((wide, tall, full));
            crate::settings::save(&st);
        }
        slint::CloseRequestResponse::HideWindow
    });
    let queue: Queue = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
    start_workers(&queue);
    WINDOW.with(|w| *w.borrow_mut() = Some(ui.as_weak()));
    let asked = asked.map(|p| crate::storage::real(&p));
    STATE.with(|s| *s.borrow_mut() = Some(State::new(asked, queue)));

    ui.on_resized(|w| {
        with(|s, ui| {
            if (s.width - w).abs() > 0.5 {
                s.width = w;
                relayout(s);
                show(s, ui);
            }
        });
    });
    ui.on_scrolled(|y| {
        with(|s, ui| {
            s.scroll = y;
            show(s, ui);
        });
    });
    ui.on_tile_clicked(|id, ctrl, shift| {
        with(|s, ui| {
            // (a plain click opens it; picking: Ctrl, Shift, the check, or any click while
            // something is already picked)
            let id = i64::from(id);
            if shift {
                pick_to(s, id, ctrl);
                show(s, ui);
            } else if ctrl || !s.selected.is_empty() {
                toggle(s, id);
                show(s, ui);
            } else if let Some(i) = s.items.iter().position(|it| it.id == id) {
                open(s, ui, i);
                fly(s, ui, i, true);
            }
        });
    });
    ui.on_check_clicked(|id, shift| {
        with(|s, ui| {
            if shift {
                // (the checks add: nothing picked so far is lost)
                pick_to(s, i64::from(id), true);
            } else {
                toggle(s, i64::from(id));
            }
            show(s, ui);
        });
    });
    ui.on_select_all(|| {
        with(|s, ui| {
            s.selected = s.items.iter().map(|i| i.id).collect();
            show(s, ui);
        });
    });
    ui.on_clear_selection(|| {
        with(|s, ui| {
            s.picked_last = None;
            s.selected.clear();
            show(s, ui);
        });
    });
    ui.on_wheel_step(|delta| {
        with(|s, ui| {
            let page = ui.get_win_height() - ui.get_grid_top();
            s.wheel.pixels(delta, std::time::Instant::now(), page)
        })
        .unwrap_or(0.0)
    });
    ui.on_scale_clicked(|v| {
        with(|s, ui| {
            // (from every photo to the stacks: the month on screen stays in sight)
            let at = s.layout.tiles.iter().find(|t| t.y + t.h > s.scroll);
            let when = at.map(|t| month_key(s.items[t.index].when));
            s.scale = v;
            show(s, ui);
            if let Some(m) = when.filter(|_| v > 0) {
                let k = if v == 2 { m.div_euclid(12) } else { m };
                let i = s.groups.iter().position(|g| g.prefix == k.to_string());
                ui.invoke_stacks_to(i.unwrap_or(0) as i32);
            }
        });
    });
    copies_page::connect(&ui);
    tidy::connect(&ui);
    ribbon::connect(&ui);
    sky_page::connect(&ui);
    stacked::connect(&ui);
    slideshow::connect(&ui);
    map_page::connect(&ui);
    private_place::connect(&ui);
    content_page::connect(&ui);
    reading_page::connect(&ui);
    marks::connect(&ui);
    albums::connect(&ui);
    connect::connect(&ui);
    keep_here::connect(&ui);
    add_photos::connect(&ui);
    save_copies::connect(&ui);
    print_page::connect(&ui);
    many::connect(&ui);
    updates::connect(&ui);
    updates::world_by_itself();
    connect::watch_icloud();
    ui.global::<F>().set_on(crate::settings::load().content);
    ui.global::<H>()
        .set_there(quick(|l| l.password()).flatten().is_some());
    ui.on_filter_kind(|k| {
        with(|s, ui| {
            if k == 9 {
                return copies_page::open(s, ui);
            }
            if k == 3 {
                return tidy::open(s, ui);
            }
            match u8::try_from(k - 3) {
                // (the one that's ticked: any again)
                Ok(n @ 1..=5) => s.stars = if s.stars == n { 0 } else { n },
                _ => s.kind = k,
            }
            filtered(s, ui);
        });
    });
    ui.on_filter_source(|i| {
        with(|s, ui| {
            s.only = usize::try_from(i)
                .ok()
                .and_then(|i| sources_by_name(s).into_iter().nth(i))
                .map(|(id, _)| id);
            filtered(s, ui);
        });
    });
    ui.on_filter_off(|| {
        with(|s, ui| {
            s.stars = 0;
            s.category = 0;
            s.only = None;
            filtered(s, ui);
        });
    });
    ui.on_soften(|new| {
        with(|s, ui| {
            let page = soft_page(s, ui);
            let picture =
                Image::from_rgba8_premultiplied(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    page.as_raw(),
                    page.width(),
                    page.height(),
                ));
            if new {
                ui.set_soft_new(picture);
            } else {
                ui.set_soft_old(picture);
            }
        });
    });
    ui.on_tab_clicked(|v| {
        with(|s, ui| {
            // (Folders starts at the top; only from a folder's own timeline it's back to that folder)
            if v == 2 && !(s.view == 0 && s.filter.is_some()) {
                s.browse = (None, String::new());
            }
            if v == 1 && !(s.view == 0 && s.album.is_some_and(|a| a > 0)) {
                s.page.inside = 0;
            }
            s.page.changing = None;
            s.view = v;
            // (Moments, from inside an album: all of them)
            if s.album.take().is_some() | s.person.take().is_some() {
                apply_filter(s);
            }
            if v == 2 {
                folders(s, ui);
            }
            if v == 1 {
                albums::shelves(s);
            }
            if v == 4 {
                look_in_bin(s);
            }
            if v == 5 {
                map_page::look(s);
            }
            show(s, ui);
            ui.invoke_stacks_to(0);
        });
    });
    ui.on_folder_clicked(|i| {
        with(|s, ui| {
            if s.view == 0 {
                return open_group(s, ui, i as usize);
            }
            if s.view == 1 {
                return albums::open_shelf(s, ui, i as usize);
            }
            let Some(f) = s.folders.get(i as usize) else {
                return;
            };
            if f.here {
                // the photos directly here: as a timeline
                let (account, prefix) = (f.account.clone(), f.prefix.clone());
                timeline_of(s, ui, account, prefix, true);
            } else {
                s.browse = (Some(f.account.clone()), f.prefix.clone());
                folders(s, ui);
            }
            show(s, ui);
        });
    });
    ui.on_crumb_clicked(|i| {
        with(|s, ui| {
            let multi = s.names.len() > 1;
            let depth = i as usize; // 0 = FOLDERS, then (an account), then folders
            let multi = multi && several(s);
            if depth == 0 && multi {
                s.browse = (None, String::new());
            } else {
                let skip = if multi { 2 } else { 1 };
                let parts: Vec<&str> = s.browse.1.split('/').filter(|p| !p.is_empty()).collect();
                let keep = depth.saturating_sub(skip - 1).min(parts.len());
                let prefix: String = parts[..keep].iter().map(|p| format!("{p}/")).collect();
                s.browse.1 = prefix;
            }
            folders(s, ui);
            show(s, ui);
        });
    });
    ui.on_zoom_timeline(|by, y| {
        with(|s, ui| zoom_timeline(s, ui, by, y));
    });
    ui.on_need_full(|| {
        with(|s, ui| {
            full_size(s, ui);
        });
    });
    ui.on_memory_clicked(|i| {
        with(|s, ui| open_memory(s, ui, i as usize));
    });
    ui.on_memories_away(|| {
        with(|s, ui| {
            let mut st = crate::settings::load();
            st.memories_seen = Some(s.today.to_string());
            crate::settings::save(&st);
            s.memories_on = false;
            memories_changed(s, ui);
            ui.set_note(tr!("Put away until tomorrow. Options can switch it off for good").into());
            ui.set_note_undo(false);
        });
    });
    ui.set_memories_on(!crate::settings::load().no_memories);
    ui.on_toggle_memories(|| {
        with(|s, ui| {
            let mut st = crate::settings::load();
            st.no_memories = !st.no_memories;
            // (switched on again: today's too)
            st.memories_seen = None;
            crate::settings::save(&st);
            s.memories_on = !st.no_memories;
            ui.set_memories_on(s.memories_on);
            memories_changed(s, ui);
        });
    });
    ui.set_share_results(crate::settings::load().share_results);
    ui.on_toggle_share_results(|| {
        with(|s, ui| {
            let mut st = crate::settings::load();
            st.share_results = !st.share_results;
            crate::settings::save(&st);
            ui.set_share_results(st.share_results);
            if st.share_results {
                share_results(s, |s, _| find_people(s));
                let accounts: Vec<String> = s.roots.keys().cloned().collect();
                std::thread::spawn(move || {
                    let not = crate::results::unsynced(accounts.iter());
                    if not.is_empty() {
                        return;
                    }
                    not.iter().for_each(|a| crate::results::make_folder(a));
                    let _ = slint::invoke_from_event_loop(|| {
                        with(|_, ui| {
                            ui.set_note(tr!("The folder {} doesn't sync to this PC, so nothing is shared yet. Add it in DriveDeck, under Folders", "Apps/DriveDeck Photos").into());
                            ui.set_note_undo(false);
                        });
                    });
                });
                return;
            }
            std::thread::spawn(move || {
                let well = crate::results::stop(&library_file());
                let _ = slint::invoke_from_event_loop(move || {
                    with(|_, ui| {
                        ui.set_note(if well {
                            tr!("This PC's results are taken out of OneDrive again").into()
                        } else {
                            tr!("Some of this PC's results can't be reached just now. They're taken out of OneDrive once they can be").into()
                        });
                        ui.set_note_undo(false);
                    });
                });
            });
        });
    });
    ui.on_folder_timeline(|| {
        with(|s, ui| {
            if let (Some(acc), prefix) = s.browse.clone() {
                timeline_of(s, ui, acc, prefix, false);
            }
        });
    });
    ui.on_clear_filter(|| {
        with(|s, ui| {
            // (out of an album: back to the albums)
            match s.album.take() {
                Some(a) if a >= 0 || a == ON_PRIVATE || a == ON_RECEIPTS => s.view = 1,
                Some(ON_THE_MAP) => {
                    s.view = 5;
                    map_page::look(s);
                }
                _ => {}
            }
            if s.person.take().is_some() {
                s.view = 3;
            }
            s.filter = None;
            apply_filter(s);
            ui.set_scroll_y(0.0);
            s.scroll = 0.0;
            show(s, ui);
        });
    });
    ui.on_open_item(|id| {
        with(|s, ui| {
            if let Some(i) = s.items.iter().position(|it| it.id == i64::from(id)) {
                open(s, ui, i);
                fly(s, ui, i, true);
            }
        });
    });
    ui.on_item_folder(|id| {
        with(|s, ui| {
            if let Some(it) = s.all.iter().find(|it| it.id == i64::from(id)) {
                let prefix = folder_of(&it.path).to_string();
                timeline_of(s, ui, it.account.clone(), prefix, false);
            }
        });
    });
    ui.on_folder_as_timeline(|i| {
        with(|s, ui| {
            if let Some(f) = s.folders.get(i as usize) {
                let (account, prefix) = (f.account.clone(), f.prefix.clone());
                timeline_of(s, ui, account, prefix, false);
            }
        });
    });
    ui.on_item_in_files(|id| {
        with(|s, ui| {
            if let Some(l) = &s.loose {
                let path = l.file.clone();
                std::thread::spawn(move || crate::desktop::show_in_file_manager(&path));
                return;
            }
            if let Some(it) = s.all.iter().find(|it| it.id == i64::from(id))
                && let Some(root) = s.roots.get(&it.account)
            {
                if it.online {
                    return only_there(ui, &it.account);
                }
                let path = root.join(&it.path);
                std::thread::spawn(move || crate::desktop::show_in_file_manager(&path));
            }
        });
    });
    ui.on_edit(|id| {
        with(|s, ui| {
            if s.loose.is_some() {
                return loose::edit(s, ui);
            }
            let Some(it) = s.all.iter().find(|i| i.id == i64::from(id)) else {
                return;
            };
            if let Some(root) = s.roots.get(&it.account) {
                let mut path = root.join(&it.path);
                if it.online {
                    // (it was fetched to be looked at)
                    match crate::online::far(&path).and_then(|f| crate::online::kept(&f)) {
                        Some(f) => path = f,
                        None => return,
                    }
                }
                ui.set_editing(true);
                crate::editor::open(ui, path, ui.get_photo());
            }
        });
    });
    let calm = ui.as_weak();
    std::thread::spawn(move || {
        let on = crate::desktop::wants_calm();
        let _ = calm.upgrade_in_event_loop(move |ui| ui.global::<T>().set_calm(on));
    });
    crate::player::setup(&ui);
    crate::editor::setup(&ui, |file, edit, copy| {
        with(|s, ui| save_edit(s, ui, file, edit, copy));
    });
    ui.on_to_original(|id| {
        with(|s, ui| {
            s.asked_for = vec![i64::from(id)];
            if let Some(t) = targets(s).pop() {
                change(s, ui, move |lib| changes::to_original(lib, t, &originals()));
            }
        });
    });
    ui.on_copy_photo(|id| {
        with(|s, ui| copy(s, ui, id, false));
    });
    ui.on_copy_file(|id| {
        with(|s, ui| copy(s, ui, id, true));
    });
    ui.on_folder_in_files(|i| {
        with(|s, ui| {
            if let Some(f) = s.folders.get(i as usize)
                && let Some(root) = s.roots.get(&f.account)
            {
                if crate::storage::only_online(root) {
                    return only_there(ui, &f.account);
                }
                // (joined piece by piece: no "/" left at the end)
                let path: PathBuf = root.join(&f.prefix).components().collect();
                std::thread::spawn(move || crate::desktop::show_in_file_manager(&path));
            }
        });
    });
    ui.on_search(|text| {
        with(|s, ui| {
            if s.query == text.trim() {
                return;
            }
            s.query = text.trim().to_string();
            s.view = 0;
            apply_filter(s);
            ui.set_scroll_y(0.0);
            s.scroll = 0.0;
            show(s, ui);
        });
    });
    ui.global::<Lens>()
        .on_pane(|x, y, w, h, radius, viewer, edge, _| {
            // (`y` is where it is on the scene: the library's moves with the photos)
            let at = crate::glass::Pane { x, y, w, h, radius };
            SCENES.with(|s| {
                s.borrow()[usize::from(viewer)]
                    .as_ref()
                    .and_then(|(scene, scale)| crate::glass::pane(scene, *scale, at, edge))
                    .map(|p| {
                        Image::from_rgba8_premultiplied(
                            SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                                p.as_raw(),
                                p.width(),
                                p.height(),
                            ),
                        )
                    })
                    .unwrap_or_default()
            })
        });
    with(ground);
    // the desktop's blur needs the window to be there: asked for as soon as it is
    let waited = std::cell::Cell::new(0);
    let blur_timer = std::rc::Rc::new(slint::Timer::default());
    let again = blur_timer.clone();
    blur_timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(30),
        move || {
            waited.set(waited.get() + 1);
            with(|s, ui| {
                if s.clipboard.is_none() {
                    s.clipboard = Clipboard::new(ui.window());
                }
                if s.blur.is_none() {
                    s.blur = crate::blur::Blur::new(ui.window());
                }
                if s.blur.is_some() || waited.get() >= 40 {
                    again.stop();
                    ground(s, ui);
                    backdrop_now(s, ui);
                    look_for_blur(s.ground == Background::Glass);
                }
            });
        },
    );
    let w = ui.as_weak();
    ui.on_toggle_full(move || {
        if let Some(ui) = w.upgrade() {
            let full = !ui.window().is_fullscreen();
            ui.window().set_fullscreen(full);
            ui.set_full(full);
        }
    });
    // (the desktop can end it too)
    let w = ui.as_weak();
    ui.on_look_full(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_full(ui.window().is_fullscreen());
        }
    });
    ui.on_toggle_glass(|| {
        with(|s, ui| {
            let works = s.blur.as_mut().is_some_and(|b| b.works());
            let can = works || s.blur_possible;
            // (glass that can't be shown looks like Glow: the next one after that)
            let from = if s.ground == Background::Glass && !works {
                Background::Glow
            } else {
                s.ground
            };
            pick_ground(s, ui, from.next(can));
        });
    });
    ui.on_pick_ground(|n| {
        let to = [Background::Glass, Background::Glow, Background::Dark];
        if let Some(to) = usize::try_from(n).ok().and_then(|n| to.get(n)) {
            with(|s, ui| pick_ground(s, ui, *to));
        }
    });
    // (pictures for checks ask for it: it would be in front of everything else)
    ui.set_welcome(if cfg!(feature = "shots") {
        std::env::var_os("DDP_WELCOME").is_some()
    } else {
        crate::settings::welcome()
    });
    ui.on_welcomed(crate::settings::welcomed);
    with(|s, ui| ui.set_maps(s.maps));
    ui.on_toggle_maps(|| {
        with(|s, ui| {
            s.maps = !s.maps;
            ui.set_maps(s.maps);
            ui.set_v_has_map(false);
            let mut st = crate::settings::load();
            st.maps = s.maps;
            crate::settings::save(&st);
            draw_own_map(s);
            draw_map(s);
            map_page::streets_changed(s, ui);
        });
    });
    let rolled = std::cell::Cell::new(None);
    ui.on_map_closer(move |closer, wheel| {
        // (a wheel that's spun, or tells of a step twice: each closeness is seen on the way)
        let now = std::time::Instant::now();
        let soon = |t: std::time::Instant| now - t < std::time::Duration::from_millis(80);
        if wheel && rolled.get().is_some_and(soon) {
            return;
        }
        rolled.set(Some(now));
        with(|s, ui| {
            if ui.get_v_has_map() {
                let z = s.street_zoom;
                s.street_zoom = if closer {
                    (z + 1).min(19)
                } else {
                    (z - 1).max(3)
                };
                if s.street_zoom != z {
                    draw_map(s);
                }
                return;
            }
            s.map_step = if closer {
                s.map_step.saturating_sub(1)
            } else {
                (s.map_step + 1).min(MAP_KM.len() - 1)
            };
            draw_own_map(s);
        });
    });
    ui.on_map_opened(|| {
        with(|s, ui| {
            let streets = ui.get_v_has_map().then_some(s.street_zoom);
            if let Some(at) = s.place.filter(|_| !s.private.open) {
                map_page::go_to(s, ui, at, streets);
            }
        });
    });
    with(|s, ui| {
        EXACT.store(s.exact, Ordering::Relaxed);
        ui.set_exact_on(s.exact);
    });
    ui.on_toggle_exact(|| {
        with(|s, ui| {
            s.exact = !s.exact;
            EXACT.store(s.exact, Ordering::Relaxed);
            ui.set_exact_on(s.exact);
            let mut st = crate::settings::load();
            st.exact_places = s.exact;
            crate::settings::save(&st);
            show_place(s, ui);
        });
    });
    ui.on_put_back(|i| {
        with(|s, ui| put_back(s, ui, i));
    });
    ui.on_bin_link(|i| {
        with(|s, _| {
            if i < 0 {
                std::thread::spawn(crate::desktop::open_bin);
                return;
            }
            let mut on: Vec<String> = onedrives(s).into_iter().map(|o| o.0).collect();
            if (i as usize) < on.len() {
                let account = on.swap_remove(i as usize);
                std::thread::spawn(move || crate::desktop::open_link(&bin_page(&account)));
            }
        });
    });
    ui.on_ask_delete(|id| {
        with(|s, ui| ask(s, ui, id, 1));
    });
    ui.on_ask_rename(|id| {
        with(|s, ui| ask(s, ui, id, 2));
    });
    ui.on_ask_move(|id| {
        with(|s, ui| ask(s, ui, id, 3));
    });
    ui.on_ask_place(|id| {
        with(|s, ui| {
            let id = i64::from(id);
            s.asked_for = about(s, ui, id);
            let n = s.asked_for.len();
            if n == 0 {
                return;
            }
            ui.set_ask_title(match n {
                1 => tr!("Where was this taken?").into(),
                n => tr!("Where were these {} taken?", words::photos(n)).into(),
            });
            let can = |t: &Target| crate::engine::place_in::can(std::path::Path::new(&t.path));
            let hold = targets(s).iter().filter(|t| can(t)).count();
            let kept = match (hold, n) {
                (h, n) if h == n => tr!("It's saved in the photo, so other apps see it too."),
                (0, 1) => tr!("This kind of file can't hold it yet, so only Photos will know."),
                (0, _) => tr!("These kinds of files can't hold it yet, so only Photos will know."),
                _ => tr!("It's saved in the photos, so other apps see it too. Videos and a few other kinds can't hold it yet: for those only Photos will know."),
            };
            let lib = Library::open(&library_file()).ok();
            let has = |id: &i64| {
                lib.as_ref()
                    .and_then(|l| l.details(*id).ok().flatten())
                    .is_some_and(|d| d.latitude.is_some())
            };
            let mut text = tr!("Type a town, or paste coordinates from a map. {}", kept);
            if s.asked_for.iter().all(has) {
                text.push(' ');
                text.push_str(&tr!("It replaces the location that's there now."));
            }
            ui.set_ask_text(text.into());
            ui.set_ask_error("".into());
            ui.set_ask_name("".into());
            ui.set_ask_new("".into());
            ui.set_ask(11);
            offer_places(s, ui, "");
        });
    });
    ui.on_do_place(|name| {
        with(|s, ui| {
            let Some(t) = s.offered.iter().find(|t| name == t.name.as_str()) else {
                return ui.set_ask_error(tr!("Pick a place from the list.").into());
            };
            let at = (t.lat, t.lon);
            let ids = std::mem::take(&mut s.asked_for);
            ui.invoke_end_ask();
            tell_place(s, ui, ids, Some(at));
        });
    });
    ui.on_no_place(|id| {
        with(|s, ui| tell_place(s, ui, vec![i64::from(id)], None));
    });
    ui.on_ask_share(|id| {
        with(|s, ui| ask_share(s, ui, i64::from(id)));
    });
    ui.on_ask_share_folder(|i| {
        with(|s, ui| {
            let Some(f) = s.folders.get(i as usize) else {
                return;
            };
            let Some(root) = s.roots.get(&f.account) else {
                return;
            };
            let at = root.join(&f.prefix);
            let name = format!("“{}”", f.name);
            let (account, prefix) = (f.account.clone(), f.prefix.clone());
            ready_to_share(s, ui, &[at], &name, true, 0);
            // (they aren't seen in it here, but whoever has the link sees them)
            let hidden = quick(|l| l.private_paths()).is_some_and(|all| {
                let mut all = all.iter();
                all.any(|(a, p)| *a == account && p.starts_with(&prefix))
            });
            if hidden && ui.get_ask() == 9 {
                let more = tr!(
                    "Photos from the private place are in it too, and would be shared as well."
                );
                ui.set_ask_text(format!("{}\n\n{more}", ui.get_ask_text()).into());
            }
        });
    });
    ui.on_do_share(|| {
        with(|s, ui| {
            if still_busy(ui) {
                return;
            }
            ui.set_busy(true);
            ui.set_ask_error("".into());
            let spots = s.share.clone();
            std::thread::spawn(move || {
                let (made, problem) = crate::share::make(&spots);
                let _ = slint::invoke_from_event_loop(move || {
                    with(|s, ui| shared(s, ui, &spots, made, problem));
                });
            });
        });
    });
    ui.on_ask_need(|n| {
        let Some(k) = need_kind(n) else { return };
        // (it asks the system what it has: not on the window's thread)
        std::thread::spawn(move || {
            let h = need::help(k);
            let _ = slint::invoke_from_event_loop(move || {
                with(|_, ui| {
                    ui.set_note("".into());
                    ui.set_ask_title(h.title.into());
                    ui.set_ask_text(h.text.into());
                    ui.set_ask_links(h.command.into());
                    ui.set_ask_store(h.store);
                    ui.set_ask_error("".into());
                    ui.set_ask(12);
                });
            });
        });
    });
    #[cfg(windows)]
    ui.on_open_store(|| {
        std::thread::spawn(|| crate::desktop::open_store(need::HEVC_IN_STORE));
    });
    ui.on_copy_line(|| {
        with(|s, ui| {
            let Some(c) = &mut s.clipboard else {
                return ui.set_ask_error(
                    tr!("Copying doesn't work on this desktop yet. Select the line and press Ctrl C.")
                        .into(),
                );
            };
            c.copy(Content::Text(ui.get_ask_links().into()));
            ui.set_ask_error("".into());
            ui.invoke_end_ask();
            ui.set_note_undo(false);
            ui.set_note(tr!("Copied. Paste it in a terminal with Ctrl Shift V").into());
        });
    });
    with(|_, ui| ui.set_offline(crate::settings::load().offline));
    ui.on_toggle_offline(|| {
        with(|s, ui| {
            let mut st = crate::settings::load();
            st.offline = !st.offline;
            crate::settings::save(&st);
            ui.set_offline(st.offline);
            map_page::streets_changed(s, ui);
        });
    });
    ui.on_add_pictures(|| {
        std::thread::spawn(|| {
            let Some(dir) = crate::desktop::pictures() else {
                return;
            };
            let _ = slint::invoke_from_event_loop(move || {
                change_sources(|st, accounts| sources::add_folder(st, accounts, &dir).err());
            });
        });
    });
    ui.on_add_onedrive(|| {
        std::thread::spawn(|| {
            let all = crate::storage::onedrive::synced_folders();
            let _ = slint::invoke_from_event_loop(move || {
                change_sources(|st, accounts| {
                    let add = |s: &crate::storage::onedrive::Synced| {
                        sources::add_folder(st, accounts, &s.root).err()
                    };
                    // (each that isn't there yet; what went wrong with the last one is said)
                    all.iter().filter_map(add).last()
                });
            });
        });
    });
    ui.on_copy_links(|| {
        with(|s, ui| {
            let n = s.links.len();
            let Some(c) = &mut s.clipboard else {
                return ui.set_ask_error(
                    tr!("Copying doesn't work on this desktop yet. Select the link and press Ctrl C.")
                        .into(),
                );
            };
            c.copy(Content::Text(s.links.join("\n")));
            ui.invoke_end_ask();
            ui.set_note_undo(false);
            ui.set_note(match n {
                1 => tr!("Link copied. Paste it in a message").into(),
                n => tr!("{n} link copied. Paste it in a message" | "{n} links copied. Paste them in a message" % n).into(),
            });
        });
    });
    ui.on_folder_typed(|text| {
        with(|s, ui| match ui.get_ask() {
            4 => offer_albums(s, ui, &text),
            13 => marks::offer(s, ui, &text),
            14 => albums::offer(s, ui, &text),
            11 => offer_places(s, ui, &text),
            6 => offer_people(s, ui, &text),
            _ => offer_folders(s, ui, &text),
        });
    });
    ui.on_heart(|id| {
        with(|s, ui| heart(s, ui, id));
    });
    ui.on_ask_album(|id| {
        with(|s, ui| ask(s, ui, id, 4));
    });
    ui.on_do_album(|name| {
        with(|s, ui| into_album(s, ui, &name));
    });
    ui.on_out_of_album(|id| {
        with(|s, ui| {
            let Some(a) = s.album else { return };
            if a == 0 {
                return heart(s, ui, id);
            }
            let ids = about(s, ui, i64::from(id));
            let name = album_name(s, a);
            let receipts = a == ON_RECEIPTS;
            mark(
                s,
                ui,
                |n| {
                    tr!(
                        "{} taken out of “{}”. Nothing was deleted",
                        words::photos(n),
                        name
                    )
                },
                |l| {
                    Ok(match receipts {
                        true => Change::NoReceipts(l.no_receipts(&ids, true)?, true),
                        false => Change::Album(a, l.set_in_album(a, &ids, false)?, false),
                    })
                },
            );
        });
    });
    // (an album's name: a new one's, or another for the one at this place of the page)
    ui.on_ask_album_name(|i| {
        with(|s, ui| albums::ask_name(s, ui, i));
    });
    ui.on_do_album_name(|name| {
        with(|s, ui| albums::named(s, ui, &name));
    });
    ui.on_delete_album(|i| {
        with(|s, ui| {
            let Some(a) = s.shelves.get(i as usize) else {
                return;
            };
            let (id, name) = (a.prefix.parse::<i64>().unwrap_or(0), a.name.clone());
            if id != 0 {
                mark(
                    s,
                    ui,
                    |_| {
                        tr!(
                            "The album “{}” is gone. Its photos are where they were",
                            name
                        )
                    },
                    |l| l.set_album_gone(id, true).map(|()| Change::AlbumGone(id)),
                );
            }
        });
    });
    let p = ui.global::<P>();
    p.on_turn_on(|| {
        with(|s, ui| {
            s.people_on = true;
            let mut st = crate::settings::load();
            st.people = true;
            crate::settings::save(&st);
            ui.global::<P>().set_problem("".into());
            ui.global::<P>().set_on(true);
            find_people(s);
            show(s, ui);
        });
    });
    p.on_look_again(|| {
        with(|s, ui| {
            people::afresh();
            // (they're about groups that won't be there)
            s.done.retain(|c| !matches!(c, Change::People(_)));
            find_people(s);
            ui.set_note(tr!("Everyone is being sorted again. The names you gave are kept").into());
            ui.set_note_undo(false);
        });
    });
    p.on_ask_off(|| {
        with(|_, ui| {
            ui.set_ask_title(tr!("Turn People off?").into());
            ui.set_ask_text(tr!("Photos then forgets every face and every name you gave. Your photos aren't touched. This can't be undone.").into());
            ui.set_ask_error("".into());
            ui.set_ask(7);
        });
    });
    ui.on_people_off(|| {
        with(people_off);
    });
    p.on_show_them(|on| {
        with(|s, ui| {
            s.hidden_too = on;
            show(s, ui);
        });
    });
    p.on_open(|i| {
        with(|s, ui| {
            if let Some(id) = s.faces.get(i as usize).copied() {
                open_person(s, ui, id);
            }
        });
    });
    p.on_here_clicked(|i| {
        with(|s, ui| {
            let Some(id) = s.faces_here.get(i as usize).copied() else {
                return;
            };
            if person_named(s, id) {
                open_person(s, ui, id);
            } else {
                ask_who(s, ui, id);
            }
        });
    });
    p.on_point(|id, pet| {
        with(|s, ui| {
            // (from the photos of someone: that one is opened first)
            let id = i64::from(id);
            if s.viewing.is_none()
                && let Some(i) = s.items.iter().position(|it| it.id == id)
            {
                open(s, ui, i);
            }
            point_at(ui, id, pet);
        });
    });
    p.on_pointed(|x, y| {
        with(|s, ui| pointed(s, ui, (x, y)));
    });
    p.on_name(|i| {
        with(|s, ui| {
            // (-1: the one whose photos are open)
            let id = usize::try_from(i)
                .ok()
                .map_or(s.person, |i| s.faces.get(i).copied());
            if let Some(id) = id {
                ask_who(s, ui, id);
            }
        });
    });
    p.on_hide(|i| {
        with(|s, ui| {
            let Some(p) = s
                .faces
                .get(i as usize)
                .and_then(|id| s.people.iter().find(|p| p.id == *id))
            else {
                return;
            };
            let (id, hide) = (p.id, !p.hidden);
            mark_people(
                s,
                ui,
                &if hide {
                    tr!("Left out of People")
                } else {
                    tr!("Shown in People again")
                },
                |l| l.hide_person(id, hide).map(|b| (b, None)),
            );
        });
    });
    ui.on_ask_report(|| {
        with(|_, ui| {
            ui.set_options(false);
            ui.set_ask_title(tr!("Report a bug").into());
            ui.set_ask_text(tr!("Say what went wrong. A new report then opens on GitHub with this in it, for you to read and send:\n\n{}", crate::report::details()).into());
            ui.set_ask_links(crate::log::for_report().into());
            ui.set_ask_error("".into());
            ui.set_ask_name("".into());
            ui.set_ask(8);
        });
    });
    ui.on_give_feedback(|| {
        std::thread::spawn(|| crate::desktop::open_link(&crate::report::feedback()));
    });
    ui.on_ask_sync(|| {
        with(|_, ui| {
            ui.set_options(false);
            ui.set_ask_title(tr!("What sync saves").into());
            ui.set_ask_text("".into());
            ui.set_ask_error("".into());
            ui.set_ask(15);
        });
    });
    ui.on_open_sync_folder(|| {
        with(|s, ui| {
            let at = s.roots.values().map(|r| r.join("Apps/DriveDeck Photos"));
            let Some(at) = at.into_iter().find(|d| d.is_dir()) else {
                return ui.set_ask_error(
                    tr!("The folder isn't there yet. Photos makes it the first time it syncs.")
                        .into(),
                );
            };
            std::thread::spawn(move || crate::desktop::open_link(&at.to_string_lossy()));
        });
    });
    ui.on_show_log(|| {
        let at = crate::log::file().to_string_lossy().into_owned();
        std::thread::spawn(move || crate::desktop::open_link(&at));
    });
    ui.on_do_report(|what| {
        with(|_, ui| {
            if what.trim().is_empty() {
                return ui.set_ask_error(tr!("Say in a few words what went wrong.").into());
            }
            // (what was shown is what goes)
            let noted = ui.get_ask_links();
            let link = crate::report::link(&what, &crate::report::details(), &noted);
            std::thread::spawn(move || crate::desktop::open_link(&link));
            ui.invoke_end_ask();
        });
    });
    ui.on_do_person(|name| {
        with(|s, ui| {
            let name = name.trim().to_string();
            if name.is_empty() {
                return ui.set_ask_error(tr!("Type a name first.").into());
            }
            let Some(id) = s.asked_for.first().copied() else {
                return;
            };
            ui.invoke_end_ask();
            mark_people(s, ui, &tr!("This is {}", name), |l| {
                // (their photos may be open: still, under the new number)
                let (to, before) = l.name_person(id, &name)?;
                Ok((before, Some((id, to))))
            });
        });
    });
    ui.on_not_them(|id| {
        with(|s, ui| {
            let Some(p) = s.person else { return };
            let ids = about(s, ui, i64::from(id));
            let who = person_name(s, p);
            let text = tr!("Not {}: {} taken out", who, words::photos(ids.len()));
            mark_people(s, ui, &text, |l| l.not_them(p, &ids).map(|b| (b, None)));
            s.selected.clear();
            show(s, ui);
        });
    });
    ui.on_bin_seen(|y, h, cols| {
        // (a moment later: the page may be drawn while the state is in use)
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            with(|s, _| {
                s.bin_screen = (y, h, cols.max(1) as usize);
                bin_pictures(s);
            });
        });
    });
    ui.on_do_delete(|| {
        with(|s, ui| {
            let mut targets = targets(s);
            let check = copies_page::to_check(s);
            let mut live = live_of(s);
            let twins = twins_of(s);
            let stay = check.is_some().then(|| copies_page::videos_that_stay(s));
            change(s, ui, move |lib| {
                if let Some(stay) = stay {
                    live.0
                        .retain(|k, _| stay.get(k).is_some_and(|v| v.iter().any(|f| f.is_file())));
                }
                let held = check.map_or(0, |c| c.keep_safe(&mut targets));
                live.add(&mut targets);
                let twins = twins.of(&targets);
                let (done, problem) =
                    changes::delete_both(lib, targets, twins, &files::home_trash());
                let why = || {
                    tr!("Some have changed since they were compared, so they stayed. Look again")
                };
                (done, problem.or_else(|| (held > 0).then(why)))
            });
        });
    });
    ui.on_do_rename(|name| {
        with(|s, ui| {
            let mut all = many::by_date(s);
            if all.len() > 1 {
                let name = name.to_string();
                change(s, ui, move |lib| many::rename(lib, all, &name));
            } else if let Some((t, more)) = all.pop() {
                change(s, ui, move |lib| {
                    let others: Vec<&Target> = more.iter().collect();
                    if !changes::may_be_called(lib, &others, &name) {
                        let why = tr!("There's already a file with that name in this folder.");
                        return (Change::Moved(Vec::new()), Some(why));
                    }
                    // (a Live Photo's video keeps the photo's name, and so does its RAW)
                    many::one_named(lib, t, more, &name)
                });
            }
        });
    });
    ui.on_do_move(|dir| {
        with(|s, ui| {
            let mut targets = targets(s);
            live_of(s).add(&mut targets);
            change(s, ui, move |lib| changes::move_to(lib, targets, &dir));
        });
    });
    ui.on_undo(|| {
        let before = with(|s, ui| {
            s.folders_before
                .take_if(|(note, _)| *note == ui.get_note().as_str())
        });
        let Some(Some((_, [old, new]))) = before else {
            with(undo);
            return;
        };
        change_sources(|st, _| {
            // (only that: what was changed in Options since then stays)
            sources::step_back(&mut st.left_out, &old.left_out, &new.left_out);
            sources::step_back(&mut st.accounts_off, &old.accounts_off, &new.accounts_off);
            sources::step_back(&mut st.folders, &old.folders, &new.folders);
            None
        });
        with(|_, ui| {
            ui.set_note(tr!("It's back as it was").into());
            ui.set_note_undo(false);
        });
    });
    ui.on_folder_pick(|i, shift| {
        with(|s, ui| {
            let Some(k) = s.folders.get(i as usize).map(FolderEntry::key) else {
                return;
            };
            // (one bar at the bottom: folders are picked, or photos)
            let photos = !s.selected.is_empty();
            s.selected.clear();
            let at = |k: &FolderKey| s.folders.iter().position(|f| f.key() == *k);
            let from = s.folder_last.as_ref().and_then(at).filter(|_| shift);
            if let Some(from) = from {
                let i = i as usize;
                let range = &s.folders[from.min(i)..=from.max(i)];
                s.folder_picks.extend(range.iter().map(FolderEntry::key));
            } else {
                s.folder_last = Some(k.clone());
                if !s.folder_picks.remove(&k) {
                    s.folder_picks.insert(k);
                }
            }
            if photos {
                return show(s, ui);
            }
            show_folders(s, ui);
        });
    });
    ui.on_folders_all(|| {
        with(|s, ui| {
            let folders = s.folders.iter().filter(|f| !f.here);
            s.folder_picks = folders.map(FolderEntry::key).collect();
            if !std::mem::take(&mut s.selected).is_empty() {
                return show(s, ui);
            }
            show_folders(s, ui);
        });
    });
    ui.on_folders_clear(|| {
        with(|s, ui| {
            s.folder_picks.clear();
            s.folder_last = None;
            show_folders(s, ui);
        });
    });
    ui.on_play_motion(|| {
        with(|s, ui| play_motion(s, ui, false));
    });
    ui.on_close_note(|| {
        with(|_, ui| ui.set_note("".into()));
    });
    ui.on_travel(|back| {
        if let Some(ui) = WINDOW.with(|w| w.borrow().as_ref().and_then(|w| w.upgrade())) {
            travel(&ui, back);
        }
    });
    {
        use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event};
        let w = ui.as_weak();
        // (where the pointer is: a window that opens under it isn't a touch)
        let at = std::cell::Cell::new((0.0, 0.0));
        #[cfg(windows)]
        let opened = std::cell::Cell::new(false);
        ui.window().on_winit_window_event(move |_, e| {
            // (it may have opened on another screen than the one that was asked about)
            #[cfg(windows)]
            if matches!(e, event::WindowEvent::RedrawRequested) && !opened.replace(true) {
                let _ = w.upgrade_in_event_loop(|ui| stays_on_the_screen(&ui));
            }
            match e {
                event::WindowEvent::CursorMoved { position: p, .. } => {
                    if at.replace((p.x, p.y)) != (p.x, p.y) {
                        private_place::touched();
                    }
                }
                event::WindowEvent::MouseInput { .. }
                | event::WindowEvent::MouseWheel { .. }
                | event::WindowEvent::KeyboardInput { .. }
                | event::WindowEvent::Touch(_)
                | event::WindowEvent::PinchGesture { .. } => private_place::touched(),
                _ => {}
            }
            let event::WindowEvent::MouseInput { state, button, .. } = e else {
                // (X11 only: on Wayland the clipboard hears of what's dropped)
                match e {
                    event::WindowEvent::HoveredFile(_) => dropping(None, true),
                    event::WindowEvent::HoveredFileCancelled => dropping(None, false),
                    event::WindowEvent::DroppedFile(p) => dropping(Some(p.clone()), false),
                    _ => {}
                }
                return EventResult::Propagate;
            };
            let back = match button {
                event::MouseButton::Back => true,
                event::MouseButton::Forward => false,
                _ => return EventResult::Propagate,
            };
            if *state == event::ElementState::Pressed {
                // (once this event is dealt with: it may open or close things)
                let _ = w.upgrade_in_event_loop(move |ui| travel(&ui, back));
            }
            EventResult::PreventDefault
        });
    }
    ui.on_back(|| {
        with(leave_photo);
    });
    ui.on_step(|d| {
        with(|s, ui| {
            if let Some(i) = s.viewing {
                let n = (i as i64 + i64::from(d)).clamp(0, s.items.len() as i64 - 1) as usize;
                if n != i {
                    // (a key held down: no movement, just the photos)
                    let now = std::time::Instant::now();
                    let quick = s
                        .stepped
                        .replace(now)
                        .is_some_and(|l| now.duration_since(l).as_millis() < 260);
                    ui.invoke_stepped(if n > i { 1 } else { -1 }, quick);
                    open(s, ui, n);
                }
            }
        });
    });
    ui.on_strip_clicked(|k| {
        with(|s, ui| {
            if let Some(i) = s.viewing {
                let n = i as i64 - 4 + i64::from(k);
                if (0..s.items.len() as i64).contains(&n) {
                    open(s, ui, n as usize);
                }
            }
        });
    });

    ui.on_options_open(|| {
        with(|s, ui| {
            ui.set_o_note("".into());
            marks::options(s, ui);
            show_options(s, ui);
        });
    });
    ui.on_option_account(|i, on| {
        change_sources(|st, _| {
            let id = OPTIONS.with(|o| o.borrow().0.get(i as usize).cloned())?;
            if id == crate::storage::icloud::ID {
                connect::icloud_on(on);
                return None;
            }
            if on {
                st.accounts_off.retain(|a| *a != id);
            } else {
                sources::leave_out(st, &id, "");
            }
            None
        });
    });
    ui.on_option_account_more(|i| {
        let id = OPTIONS.with(|o| o.borrow().0.get(i as usize).cloned());
        if let Some(id) = id {
            with(|_, ui| connect::more(ui, id));
        }
    });
    ui.on_option_remove_folder(|i| {
        change_sources(|st, _| {
            let id = OPTIONS.with(|o| o.borrow().1.get(i as usize).cloned())?;
            sources::leave_out(st, &id, "");
            None
        });
    });
    ui.on_option_show_again(|i| {
        change_sources(|st, _| {
            let it = OPTIONS.with(|o| o.borrow().2.get(i as usize).cloned())?;
            st.left_out.retain(|l| *l != it);
            None
        });
    });
    ui.on_option_add_folder(|| pick(tr!("Add a folder to Photos"), sources::add_folder));
    ui.on_option_leave_out(|| pick(tr!("Leave a folder out of Photos"), sources::leave_out_path));
    // (-1: the ones that are picked)
    ui.on_folder_leave_out(|i| {
        let Some((keys, note)) = with(|s, _| {
            let picked = |f: &&FolderEntry| s.folder_picks.contains(&f.key());
            let some: Vec<&FolderEntry> = match usize::try_from(i) {
                Ok(i) => s.folders.get(i).into_iter().collect(),
                Err(_) => s.folders.iter().filter(picked).collect(),
            };
            let note = match some[..] {
                [] => String::new(),
                [f] if f.here => {
                    let folder = f.prefix.trim_end_matches('/').rsplit('/').next();
                    let name = folder.filter(|n| !n.is_empty()).map(str::to_string);
                    let name = name.or_else(|| s.names.get(&f.account).cloned());
                    tr!(
                        "The photos in {} that aren't in a subfolder are left out. You can bring them back in Options",
                        name.unwrap_or_default()
                    )
                }
                [f] => tr!(
                    "{} is left out of Photos. You can bring it back in Options",
                    f.name
                ),
                _ => tr!(
                    "{} are left out of Photos. You can bring them back in Options",
                    tr!("{n} folder" | "{n} folders" % some.len() as u64)
                ),
            };
            (some.iter().map(|f| f.key()).collect::<Vec<_>>(), note)
        }) else {
            return;
        };
        if keys.is_empty() {
            return;
        }
        let before = crate::settings::load();
        change_sources(|st, _| {
            for (id, prefix, here) in &keys {
                if *here {
                    sources::leave_out_loose(st, id, prefix);
                } else {
                    sources::leave_out(st, id, prefix);
                }
            }
            None
        });
        with(|s, ui| {
            s.folder_picks.clear();
            s.folder_last = None;
            ui.set_folders_picked(0);
            s.folders_before = Some((note.clone(), [before, crate::settings::load()]));
            ui.set_note(note.into());
            ui.set_note_undo(true);
        });
    });

    use_sources(accounts);
    if let Some(n) = start_note {
        ui.set_note(n.into());
    }
    // the scene behind the panels: looked at often, drawn only when it has to be
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(40),
        || {
            with(|s, ui| {
                new_day(s, ui);
                share_now_and_then(s);
                if crate::bright::changed(ui) {
                    light_again(s, ui);
                }
                if let Some(c) = &mut s.clipboard {
                    c.tend();
                    // (on Windows the window itself hears of it)
                    #[cfg(not(windows))]
                    {
                        let n = ui.global::<N>();
                        if n.get_over() != c.over() {
                            n.set_over(c.over());
                        }
                    }
                    if let Some(files) = c.came() {
                        add_photos::begin(files, None);
                    }
                }
                // (the desktop's blur can be switched on or off while Photos is open)
                let can = s.blur.as_mut().is_some_and(|b| b.works());
                if can != ui.get_glass_can() {
                    ground(s, ui);
                }
                backdrop(s, ui);
            });
        },
    );
    #[cfg(feature = "shots")]
    let _shot_timers = shot.map(|shot| take_shot(&ui, shot));
    let ended = ui.run();
    CLOSED.store(true, Ordering::Release);
    // (a video that's open just now didn't end Photos)
    crate::engine::tried::notes().let_go();
    // (closed in the middle of a delete or a save: that's finished first)
    while WORKING.load(Ordering::Acquire) > 0 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    crate::engine::tried::notes().leave();
    ended
}

/// Windows opens a window as big as it's told, also one that goes over the edge of the screen or under the taskbar. So the first one, and
/// one that was left on a larger screen, get no bigger than the room there is, and may be made that small.
#[cfg(windows)]
fn fits_the_screen(ui: &PhotosWindow, wanted: (f32, f32)) {
    if let Some(room) = crate::desktop::room() {
        let (w, h) = fit(ui, room, wanted);
        ui.window().set_size(slint::LogicalSize::new(w, h));
    }
}

#[cfg(windows)]
fn fit(ui: &PhotosWindow, room: (f32, f32), wanted: (f32, f32)) -> (f32, f32) {
    let (size, least) = crate::desktop::fitting(room, wanted);
    ui.set_least_w(least.0);
    ui.set_least_h(least.1);
    size
}

/// The same for the screen that it did open on, and all of it is on there.
#[cfg(windows)]
fn stays_on_the_screen(ui: &PhotosWindow) {
    use slint::winit_030::{WinitWindowAccessor, winit::dpi::PhysicalPosition};
    let win = ui.window();
    if win.is_maximized() || win.is_fullscreen() {
        return;
    }
    let scale = win.scale_factor();
    let is = win.size().to_logical(scale);
    let Some((area, frame)) = win
        .with_winit_window(|w| {
            let (at, out, inside) = (w.outer_position().ok()?, w.outer_size(), w.inner_size());
            let area =
                crate::desktop::free_area([at.x, at.y, out.width as i32, out.height as i32])?;
            let frame = (
                out.width as i32 - inside.width as i32,
                out.height as i32 - inside.height as i32,
            );
            Some((area, frame))
        })
        .flatten()
    else {
        return;
    };
    let room = (
        (area[2] - frame.0) as f32 / scale,
        (area[3] - frame.1) as f32 / scale,
    );
    let size = fit(ui, room, (is.width, is.height));
    if size.0 < is.width.floor() || size.1 < is.height.floor() {
        win.set_size(slint::LogicalSize::new(size.0, size.1));
    }
    let out = (
        (size.0 * scale) as i32 + frame.0,
        (size.1 * scale) as i32 + frame.1,
    );
    win.with_winit_window(|w| {
        let Ok(at) = w.outer_position() else { return };
        let to = crate::desktop::inside(area, [at.x, at.y, out.0, out.1]);
        if to != (at.x, at.y) {
            w.set_outer_position(PhysicalPosition::new(to.0, to.1));
        }
    });
}

/// How far across the little map can be, in km.
const MAP_KM: [f64; 5] = [40.0, 120.0, 450.0, 2000.0, 9000.0];

/// Its streets start so close that they can be told apart, with their names: some 500 m across.
const STREET_ZOOM: u32 = 16;
/// How big it is in the window: higher with streets.
const MAP_WIDE: u32 = 296;
const MAP_HIGH: u32 = 120;
const STREETS_HIGH: u32 = 190;

/// Draws the app's own map around the photo being viewed: nobody is asked for anything.
fn draw_own_map(s: &State) {
    let Some((lat, lon)) = s.place else { return };
    let km = MAP_KM[s.map_step];
    let high = if s.maps { STREETS_HIGH } else { MAP_HIGH };
    let opened = (s.view_gen, s.map_step, s.place, s.maps);
    std::thread::spawn(move || {
        // (twice its size in the window, for sharp screens)
        let view = crate::world::View {
            lat,
            lon,
            km,
            across: 0.0,
            w: MAP_WIDE * 2,
            h: high * 2,
        };
        let Some(m) = crate::world::render(view) else {
            return;
        };
        // (far out, the full list would have millions to look through)
        let places = if km < 500.0 {
            crate::places::Places::open()
        } else {
            crate::places::Places::towns()
        };
        let towns = places
            .map(|mut p| crate::world::labels(&mut p, view))
            .unwrap_or_default();
        let buf =
            SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(m.as_raw(), m.width(), m.height());
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                if (s.view_gen, s.map_step, s.place, s.maps) == opened {
                    ui.set_v_map(Image::from_rgba8(buf));
                    let towns: Vec<Town> = towns
                        .into_iter()
                        .map(|t| Town {
                            x: t.x / 2.0,
                            y: t.y / 2.0,
                            name: t.name.into(),
                        })
                        .collect();
                    ui.set_v_towns(ModelRc::new(VecModel::from(towns)));
                }
            });
        });
    });
}

/// Fetches and shows the streets around the photo being viewed, if they're on. Off, nothing is asked
/// of the map's server: its tiles would tell it where the photo was taken.
fn draw_map(s: &State) {
    // (goes up when others are wanted, or none: what's on its way stops)
    static WANTED: AtomicU64 = AtomicU64::new(0);
    let turn = WANTED.fetch_add(1, Ordering::AcqRel) + 1;
    let Some(at) = s.place.filter(|_| s.maps) else {
        return;
    };
    let (opened, z) = (s.view_gen, s.street_zoom);
    let on =
        move || WANTED.load(Ordering::Acquire) == turn && CURRENT.load(Ordering::Relaxed) == opened;
    // (rushing past photos, or from far to close, asks for nothing on the way)
    slint::Timer::single_shot(std::time::Duration::from_millis(250), move || {
        if !on() {
            return;
        }
        std::thread::spawn(move || {
            let mut some = false;
            let show = |img: Option<SharedPixelBuffer<Rgba8Pixel>>| {
                let _ = slint::invoke_from_event_loop(move || {
                    with(|s, ui| {
                        if on() && s.maps {
                            ui.set_v_has_map(img.is_some());
                            ui.set_v_streets(img.map(Image::from_rgba8).unwrap_or_default());
                        }
                    });
                });
            };
            crate::map::streets(at, z, (MAP_WIDE, STREETS_HIGH), &on, &mut |img| {
                some = true;
                show(Some(SharedPixelBuffer::clone_from_slice(
                    img.as_raw(),
                    img.width(),
                    img.height(),
                )));
            });
            // (they can't be had: the map inside the app)
            if !some {
                show(None);
            }
        });
    });
}

/// Says where the photo being viewed was taken: the names kept for its spot, else worked out now;
/// and, if that's turned on, asks OpenStreetMap for the exact place, once per spot.
/// Why a photo may have no location. `camera`: it says what took it, so it's likely the original.
fn no_place(video: bool, camera: bool) -> String {
    if video {
        tr!(
            "This video doesn't say where it was taken. Location may have been off, or it was sent through an app that removes it."
        )
    } else if camera {
        tr!(
            "This photo doesn't say where it was taken. The camera may not have had location turned on, or it was removed when the photo was edited or shared."
        )
    } else {
        tr!(
            "This photo doesn't say where it was taken, or with which camera. It may be a download or a screenshot, or have been sent through an app that removes those details."
        )
    }
}

fn show_place(s: &State, ui: &PhotosWindow) {
    ui.set_v_place("".into());
    ui.set_v_near("".into());
    ui.set_v_exact("".into());
    ui.set_v_exact_busy(false);
    let Some((lat, lon)) = s.place else {
        ui.set_v_coords("".into());
        return;
    };
    ui.set_v_coords(
        format!(
            "{:.4}° {} · {:.4}° {}",
            lat.abs(),
            if lat < 0.0 { "S" } else { "N" },
            lon.abs(),
            if lon < 0.0 { "W" } else { "E" }
        )
        .into(),
    );
    let spot = crate::places::spot(lat, lon);
    let kept = quick(|l| l.spot(spot)).flatten().unwrap_or_default();
    ui.set_v_place(kept.town.as_str().into());
    ui.set_v_near(kept.near.as_str().into());
    ui.set_v_exact(kept.exact.clone().unwrap_or_default().into());
    let ask = s.exact && kept.exact.is_none() && s.loose.is_none();
    if kept.list != 0 && !ask {
        return;
    }
    ui.set_v_exact_busy(ask);
    let opened = s.view_gen;
    CURRENT.store(opened, Ordering::Relaxed);
    std::thread::spawn(move || {
        if kept.list == 0
            && let Some(mut places) = crate::places::Places::open()
        {
            let p = places.name(lat, lon).unwrap_or_default();
            // (not kept here: the background pass does that, for every photo)
            let _ = slint::invoke_from_event_loop(move || {
                with(|s, ui| {
                    if s.view_gen == opened {
                        ui.set_v_place(p.town.as_str().into());
                        ui.set_v_near(p.near.as_str().into());
                    }
                });
            });
        }
        if !ask {
            return;
        }
        let server = crate::settings::load()
            .place_server
            .unwrap_or_else(|| crate::lookup::SERVER.into());
        let wanted = || CURRENT.load(Ordering::Relaxed) == opened && EXACT.load(Ordering::Relaxed);
        let found = crate::lookup::ask(&server, spot, &wanted);
        if let Some(e) = &found
            && let Ok(l) = Library::open(&library_file())
        {
            let _ = l.put_exact(spot, e);
        }
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                if found.is_some() {
                    forget_texts(s);
                    if !s.query.is_empty() {
                        find_texts(s);
                    }
                }
                if s.view_gen == opened {
                    ui.set_v_exact_busy(false);
                    ui.set_v_exact(found.unwrap_or_default().name.as_str().into());
                }
            });
        });
    });
}

/// Works out the names of every spot that has none yet (or has an older list's), in the
/// background and on this computer only, so search finds photos by place.
/// The town of every photo with a location, as far as they're named.
fn towns(lib: &Library) -> HashMap<i64, String> {
    let spots = lib.spots().unwrap_or_default();
    lib.coordinates()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(id, (lat, lon))| {
            let place = &spots.get(&crate::places::spot(lat, lon))?.town;
            let town = place.split(", ").next().filter(|t| !t.is_empty())?;
            Some((id, town.to_string()))
        })
        .collect()
}

type Placed = ((f64, f64), String);

fn placed(lib: &Library) -> HashMap<i64, Placed> {
    let spots = lib.spots().unwrap_or_default();
    let name = |(lat, lon)| {
        let spot = spots.get(&crate::places::spot(lat, lon));
        spot.map(|s| s.town.clone()).unwrap_or_default()
    };
    let all = lib.coordinates().unwrap_or_default().into_iter();
    all.map(|(id, at)| (id, (at, name(at)))).collect()
}

/// The heading's small line about what's on screen: "SEATTLE, TACOMA · 12–15 DEC". `seen`: when
/// each photo was taken, newest first, and its town.
fn on_screen<'a>(seen: impl Iterator<Item = (i64, Option<&'a str>)>) -> String {
    let mut ends: Option<(i64, i64)> = None;
    let mut towns: Vec<(&str, usize)> = Vec::new();
    for (when, town) in seen {
        ends = Some((ends.map_or(when, |e| e.0), when));
        if let Some(t) = town {
            match towns.iter_mut().find(|x| x.0 == t) {
                Some(x) => x.1 += 1,
                None => towns.push((t, 1)),
            }
        }
    }
    let Some((new, old)) = ends else {
        return String::new();
    };
    // (the most photographed first; as many as fit)
    towns.sort_by_key(|t| std::cmp::Reverse(t.1));
    let more = towns.len().saturating_sub(3);
    let mut places = towns
        .iter()
        .take(3)
        .map(|t| t.0)
        .collect::<Vec<_>>()
        .join(", ");
    if more > 0 {
        places.push_str(&format!(" {}", tr!("+ {} more", more)));
    }
    let (a, b) = (local_time(old), local_time(new));
    let dates = words::span(&a, &b);
    let line = [places, dates]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    words::caps(&line)
}

fn name_places() {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        let named = name_places_now(&library_file()).unwrap_or(0);
        BUSY.store(false, Ordering::Release);
        if named > 0 {
            let _ = slint::invoke_from_event_loop(|| {
                let (towns, placed) = Library::open(&library_file())
                    .map(|l| (towns(&l), placed(&l)))
                    .unwrap_or_default();
                known_changed();
                with(|s, ui| {
                    forget_texts(s);
                    s.towns = towns;
                    s.placed = placed;
                    memories_again(s, ui);
                    if !s.query.is_empty() {
                        apply_filter(s);
                    }
                    show(s, ui);
                });
                // (more may have come while these were named)
                name_places();
            });
        }
    });
}

fn name_places_now(file: &std::path::Path) -> Option<usize> {
    let lib = Library::open(file).ok()?;
    let mut places = crate::places::Places::open()?;
    let version = places.version();
    let kept = lib.spots().ok()?;
    let mut todo: Vec<(i32, i32)> = lib
        .coordinates()
        .ok()?
        .values()
        .map(|&(lat, lon)| crate::places::spot(lat, lon))
        .filter(|k| kept.get(k).is_none_or(|n| n.list != version))
        .collect();
    // (neighbours together: the list is read a piece at a time)
    todo.sort_unstable();
    todo.dedup();
    for some in todo.chunks(200) {
        let named: Vec<_> = some
            .iter()
            .map(|&k| {
                let at = (f64::from(k.0) / 1000.0, f64::from(k.1) / 1000.0);
                (k, places.name(at.0, at.1).unwrap_or_default())
            })
            .collect();
        lib.batch(|l| {
            named
                .iter()
                .try_for_each(|(k, p)| l.put_spot(*k, version, p))
        })
        .ok()?;
    }
    Some(todo.len())
}

/// Saves what the window shows after a few seconds, then quits. `shot::from_env` has checked that
/// it's the made-up library.
#[cfg(feature = "shots")]
fn take_shot(ui: &PhotosWindow, shot: crate::shot::Shot) -> [slint::Timer; 3] {
    use slint::TimerMode::SingleShot;
    use std::time::Duration;
    let timers = [
        slint::Timer::default(),
        slint::Timer::default(),
        slint::Timer::default(),
    ];
    let w = ui.as_weak();
    let film = shot.out.with_extension("");
    let out = shot.out;
    // (one that isn't kept, a moment before: a still window isn't drawn again here, so what came last
    // would only begin to fade in with the picture itself)
    let first = ui.as_weak();
    let at = Duration::from_millis(shot.after * 1000 - 600);
    slint::Timer::single_shot(at, move || {
        if let Some(ui) = first.upgrade() {
            let _ = ui.window().take_snapshot();
        }
    });
    timers[0].start(SingleShot, Duration::from_secs(shot.after), move || {
        // (the whole made-up desktop, with what's under the window too)
        if std::env::var_os("DDP_DESK").is_some() {
            let _ = std::process::Command::new("spectacle")
                .args(["-b", "-n", "-f", "-o"])
                .arg(&out)
                .status();
            let _ = slint::quit_event_loop();
            return;
        }
        if let Some(ui) = w.upgrade()
            && let Ok(shot) = ui.window().take_snapshot()
            && let Some(img) =
                RgbaImage::from_raw(shot.width(), shot.height(), shot.as_bytes().to_vec())
        {
            let _ = img.save(&out);
        }
        let _ = slint::quit_event_loop();
    });
    if let Some(tab) = shot.tab {
        let w = ui.as_weak();
        timers[1].start(SingleShot, Duration::from_secs(3), move || {
            if let Some(ui) = w.upgrade() {
                ui.invoke_tab_clicked(tab);
                if let Some(n) = shot.folder {
                    ui.invoke_folder_clicked(n);
                }
            }
        });
    }
    if let Some(text) = shot.typed {
        let w = ui.as_weak();
        slint::Timer::single_shot(Duration::from_secs(3), move || {
            use slint::platform::{Key, WindowEvent};
            let Some(ui) = w.upgrade() else { return };
            let send = |e| ui.window().dispatch_event(e);
            let ctrl: slint::SharedString = Key::Control.into();
            send(WindowEvent::KeyPressed { text: ctrl.clone() });
            send(WindowEvent::KeyPressed { text: "k".into() });
            send(WindowEvent::KeyReleased { text: "k".into() });
            send(WindowEvent::KeyReleased { text: ctrl });
            for c in text.chars() {
                send(WindowEvent::KeyPressed { text: c.into() });
                send(WindowEvent::KeyReleased { text: c.into() });
            }
        });
    }
    for (n, click) in shot.clicks.iter().flat_map(|c| c.split(',')).enumerate() {
        let place = n;
        use slint::platform::{PointerEventButton, WindowEvent};
        // ("back" and "forward": the mouse's side buttons)
        if let Some(back) = [("back", true), ("forward", false)]
            .iter()
            .find(|b| b.0 == click.trim())
            .map(|b| b.1)
        {
            let w = ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(5250 + 700 * n as u64), move || {
                if let Some(ui) = w.upgrade() {
                    travel(&ui, back);
                }
            });
            continue;
        }
        // ("key f": that key)
        if let Some(key) = click.trim().strip_prefix("key ") {
            let (w, key) = (ui.as_weak(), slint::SharedString::from(key));
            slint::Timer::single_shot(Duration::from_millis(5250 + 700 * n as u64), move || {
                if let Some(ui) = w.upgrade() {
                    let text = key.clone();
                    ui.window().dispatch_event(WindowEvent::KeyPressed { text });
                    (ui.window()).dispatch_event(WindowEvent::KeyReleased { text: key });
                }
            });
            continue;
        }
        // ("tidy 1": that page of Tidy up)
        if let Some(n) = click.trim().strip_prefix("tidy ") {
            let (w, chore) = (ui.as_weak(), n.parse().unwrap_or(0));
            let at = 5250 + 700 * place as u64;
            slint::Timer::single_shot(Duration::from_millis(at), move || {
                if let Some(ui) = w.upgrade() {
                    ui.global::<Tidy>().invoke_open();
                    ui.global::<Tidy>().invoke_choose(chore);
                    // ("tidy 71": its first month, being sorted)
                    if chore > 10 {
                        ui.global::<Tidy>().invoke_choose(chore / 10);
                        ui.global::<Tidy>().invoke_tick_group(0);
                    }
                }
            });
            continue;
        }
        // ("drop /a/file.jpg|/a/folder": as if dropped on the window)
        if let Some(files) = click.trim().strip_prefix("drop ") {
            let files: Vec<PathBuf> = files.split('|').map(PathBuf::from).collect();
            slint::Timer::single_shot(Duration::from_millis(5250 + 700 * n as u64), move || {
                add_photos::begin(files, None);
            });
            continue;
        }
        let mut parts = click.split_whitespace();
        let button = match parts.next() {
            Some("right") => PointerEventButton::Right,
            // ("left"; "shift" and "ctrl": left with that key held; "zoom x y 120": Ctrl and the wheel)
            _ => PointerEventButton::Left,
        };
        let held = match click.split_whitespace().next() {
            Some("shift") => Some(slint::platform::Key::Shift),
            Some("ctrl" | "zoom") => Some(slint::platform::Key::Control),
            // ("wheel x y -60 12": twelve notches down, quickly)
            _ => None,
        };
        let mut at = || {
            parts
                .next()
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(0.0)
        };
        let position = slint::LogicalPosition::new(at(), at());
        // ("drag x y x2 y2": pressed at one place and let go at the other)
        let drag = click.trim().starts_with("drag ");
        let (wheel, times) = (at(), at());
        let to = slint::LogicalPosition::new(wheel, times);
        let (wheel, times) = (if drag { 0.0 } else { wheel }, times.max(1.0) as u64);
        let typed = click.trim().strip_prefix("type ").map(str::to_string);
        // ("size 1200 800": the window that big)
        if click.trim().starts_with("size ") {
            let w = ui.as_weak();
            let at = 5000 + 700 * n as u64;
            slint::Timer::single_shot(Duration::from_millis(at), move || {
                if let Some(ui) = w.upgrade() {
                    let size = slint::LogicalSize::new(position.x, position.y);
                    ui.window().set_size(size);
                }
            });
            continue;
        }
        // ("film": six pictures, 45 ms apart, of what the click after it does)
        if click.trim() == "film" {
            for k in 0..6u64 {
                let (w, out) = (ui.as_weak(), film.clone());
                let at = 5000 + 700 * (n as u64 + 1) + 250 + 45 * k + 5;
                slint::Timer::single_shot(Duration::from_millis(at), move || {
                    if let Some(ui) = w.upgrade()
                        && let Ok(p) = ui.window().take_snapshot()
                        && let Some(img) =
                            RgbaImage::from_raw(p.width(), p.height(), p.as_bytes().to_vec())
                    {
                        let _ = imageops::thumbnail(&img, img.width() / 2, img.height() / 2)
                            .save(format!("{}-{k}.png", out.display()));
                    }
                });
            }
            continue;
        }
        let w = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(5000 + 700 * n as u64), move || {
            let Some(ui) = w.upgrade() else { return };
            let send = |e| ui.window().dispatch_event(e);
            if typed.is_none() {
                send(WindowEvent::PointerMoved { position });
            }
            // (the click comes a moment after, as a hand's does: what a hover changes has changed)
            let w = ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(250), move || {
                let Some(ui) = w.upgrade() else { return };
                let send = |e| ui.window().dispatch_event(e);
                if let Some(k) = held {
                    send(WindowEvent::KeyPressed { text: k.into() });
                }
                if let Some(text) = &typed {
                    // ("type words": into whatever has the keyboard; ~ is Enter, ^ is Esc)
                    for c in text.chars() {
                        let c = match c {
                            '~' => '\n',
                            '^' => slint::platform::Key::Escape.into(),
                            '↓' => slint::platform::Key::DownArrow.into(),
                            '→' => slint::platform::Key::RightArrow.into(),
                            c => c,
                        };
                        send(WindowEvent::KeyPressed { text: c.into() });
                        send(WindowEvent::KeyReleased { text: c.into() });
                    }
                } else if wheel == 0.0 {
                    send(WindowEvent::PointerPressed { position, button });
                    for i in 1..=if drag { 12 } else { 0 } {
                        let part = i as f32 / 12.0;
                        send(WindowEvent::PointerMoved {
                            position: slint::LogicalPosition::new(
                                position.x + (to.x - position.x) * part,
                                position.y + (to.y - position.y) * part,
                            ),
                        });
                    }
                    let position = if drag { to } else { position };
                    send(WindowEvent::PointerReleased { position, button });
                } else {
                    for i in 0..times {
                        let w = ui.as_weak();
                        let turn = move || {
                            if let Some(ui) = w.upgrade() {
                                ui.window().dispatch_event(WindowEvent::PointerScrolled {
                                    position,
                                    delta_x: 0.0,
                                    delta_y: wheel,
                                });
                            }
                        };
                        // (the first one now, while Ctrl is held)
                        if i == 0 {
                            turn();
                        } else {
                            slint::Timer::single_shot(Duration::from_millis(40 * i), turn);
                        }
                    }
                }
                if let Some(k) = held {
                    send(WindowEvent::KeyReleased { text: k.into() });
                }
            });
        });
    }
    if let Some(text) = shot.search
        && let Some(ui) = ui.as_weak().upgrade()
    {
        let w = ui.as_weak();
        slint::Timer::single_shot(Duration::from_secs(3), move || {
            if let Some(ui) = w.upgrade() {
                ui.set_search_text(text.as_str().into());
                ui.invoke_search(text.as_str().into());
            }
        });
    }
    if let Some(n) = shot.open {
        timers[2].start(SingleShot, Duration::from_secs(4), move || {
            with(|s, ui| {
                if n < s.items.len() {
                    open(s, ui, n);
                }
            });
        });
    }
    timers
}

/// What a photo says about itself: its size, the camera, and where it was taken.
fn tell_about(s: &mut State, ui: &PhotosWindow, it: &Item, d: &Details) {
    ui.set_v_exposure(d.exposure_line().into());
    ui.set_v_camera(d.camera_line().into());
    let mut size = how_big(d.size);
    if let (Some(w), Some(h)) = (d.width, d.height) {
        size = format!("{w} × {h} · {size}");
    }
    if let Some(t) = it.seconds {
        size = format!("{} · {size}", clock(t));
    }
    ui.set_v_size(size.into());
    ui.set_v_hdr(hdr_words(it).into());
    ui.set_v_has_map(false);
    ui.set_v_map(Image::default());
    ui.set_v_towns(ModelRc::default());
    s.place = None;
    ui.set_v_no_place(no_place(it.video, d.make.is_some() || d.model.is_some()).into());
    if let (Some(lat), Some(lon)) = (d.latitude, d.longitude) {
        s.place = Some((lat, lon));
        draw_own_map(s);
        draw_map(s);
    }
    show_place(s, ui);
    ui.set_v_full_width(d.width.unwrap_or(0) as f32);
    ui.set_v_full_height(d.height.unwrap_or(0) as f32);
}

/// Opens item `i` in the viewer: its thumbnail at once, the full picture and the map when ready.
fn open(s: &mut State, ui: &PhotosWindow, i: usize) {
    (s.viewing, s.loose) = (Some(i), None);
    ui.global::<P>().set_pointing(0);
    ui.set_v_loose(false);
    ui.set_viewed_id(s.items[i].id as i32);
    ui.set_light(false);
    s.view_gen += 1;
    CURRENT.store(s.view_gen, Ordering::Relaxed);
    let opened = s.view_gen;
    let it = s.items[i].clone();
    let path = s.roots.get(&it.account).map(|r| r.join(&it.path));
    let d = quick(|l| l.details(it.id)).flatten().unwrap_or_default();

    ui.set_photo(s.images.get(&it.id).cloned().unwrap_or_default());
    let name = std::path::Path::new(&it.path)
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    ui.set_v_title(name.into());
    ui.set_v_when(
        tr!(
            "{} · {} OF {}",
            words::caps(&day_and_time(&it)),
            i + 1,
            s.items.len()
        )
        .into(),
    );
    ui.set_v_far(it.online);
    ui.set_v_service(i32::from(drivedeck_core::nextcloud::is_id(&it.account)));
    ui.set_v_text(reading_page::says(s, it.id));
    let accounts: Vec<String> = everywhere(s, &it).map(|i| i.account.clone()).collect();
    let synced = accounts.iter().any(|a| s.synced.contains(a));
    let said =
        move |text: String| crate::storage::said_of_all(accounts.iter().map(String::as_str), text);
    // (what has to be asked of the drive comes a moment later: one that sleeps takes seconds)
    ui.set_v_where_kept(
        if synced {
            said(tr!("On OneDrive"))
        } else {
            String::new()
        }
        .into(),
    );
    ui.set_v_problem("".into());
    ui.set_v_fetched(-1.0);
    ui.set_v_need(0);
    ui.set_v_can_edit(false);
    stacked::tell(s, ui, it.id);
    ui.set_v_moves(it.moves || s.live.contains_key(&it.id));
    ui.set_v_heart(s.hearts.contains(&it.id));
    marks::here(s, ui, it.id);
    let id = it.id;
    show_faces_here(s, ui, id);
    ui.set_v_edited(false);
    ui.set_v_told_in(quick(|l| l.place_in_file(it.id)).unwrap_or(false));
    ui.set_v_own(quick(|l| l.own_place(it.id)).flatten().is_some());
    ui.set_v_told(d.latitude.is_some() && quick(|l| l.told_place(it.id)).flatten().is_some());
    tell_about(s, ui, &it, &d);
    ui.set_v_file_name(
        std::path::Path::new(&it.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into(),
    );
    ui.set_v_file(
        {
            // (with several accounts: which one, or all it's in)
            let place = |i: &Item| {
                let top = match s.names.get(&i.account) {
                    Some(n) if s.names.len() > 1 || !s.synced.contains(&i.account) => n.clone(),
                    _ => crate::storage::said_of(&i.account, "OneDrive".into()),
                };
                match i.path.rsplit_once('/') {
                    Some((folder, _)) => format!("{top}/{folder}"),
                    None => top,
                }
            };
            let all: Vec<String> = everywhere(s, &it).map(place).collect();
            all.join("\n")
        }
        .into(),
    );

    show_strip(s, ui);

    if let Some(small) = s.small.get(&it.id).cloned() {
        let size = (ui.get_win_width(), ui.get_win_height());
        std::thread::spawn(move || behind(&small, size, opened));
    }
    ui.set_viewing(true);

    ui.invoke_zoom_reset();
    crate::player::close(ui);
    let Some(path) = path else { return };
    if ui.get_v_moves() {
        moves_by_itself(ui, opened);
    }
    let video = it.video;
    let original = quick(|l| l.original(it.id)).flatten();
    if !video {
        read_photo(path.clone(), opened, 2560, shines(ui, &it));
    }
    std::thread::spawn(move || {
        let there = path.exists();
        let far = (!there).then(|| crate::online::far(&path)).flatten();
        let online = far.is_some();
        // (a video plays while it's still being fetched)
        let plays = match far.filter(|_| video) {
            Some(f) if CURRENT.load(Ordering::Relaxed) == opened => {
                Some(crate::online::stream(&f).map_err(|e| e.words))
            }
            Some(_) => return,
            None => (video && there).then_some(Ok(path.clone())),
        };
        let edited = original.is_some_and(|f| std::path::Path::new(&f).exists());
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                if s.view_gen != opened {
                    return;
                }
                ui.set_v_where_kept(
                    said(match (synced, there) {
                        _ if online => tr!("Only on OneDrive"),
                        (true, true) => tr!("On OneDrive and this PC"),
                        (true, false) => tr!("On OneDrive"),
                        (false, true) => tr!("Only on this PC"),
                        (false, false) => tr!("Not here just now"),
                    })
                    .into(),
                );
                // (it may have turned out meanwhile that it can't be read)
                ui.set_v_can_edit(
                    !video && there && save::editable(&path) && ui.get_v_problem().is_empty(),
                );
                ui.set_v_edited(edited);
                match plays {
                    Some(Ok(file)) => crate::player::open(ui, file),
                    Some(Err(why)) => ui.set_v_problem(why.into()),
                    None => {}
                }
            });
        });
    });
}

/// Behind the viewer's glass: the photo itself, small and blurred. Not on the window's thread.
fn behind(small: &RgbaImage, (w, h): (f32, f32), opened: u64) {
    let side = |v: f32| ((v / 4.0) as u32).max(8);
    let mut back = imageops::fast_blur(
        &imageops::resize(small, side(w), side(h), imageops::FilterType::Triangle),
        10.0,
    );
    // (kept dark, so the glass reads as glass over a bright photo too)
    for p in back.pixels_mut() {
        for c in &mut p.0[..3] {
            *c = (f32::from(*c) * 0.45) as u8;
        }
    }
    let picture = pixels(&back);
    let _ = slint::invoke_from_event_loop(move || {
        with(|s, ui| {
            if s.view_gen == opened {
                put_scene(ui, true, back, 4.0);
                ui.set_view_backdrop(Image::from_rgba8(picture));
            }
        });
    });
}

fn pixels(i: &RgbaImage) -> SharedPixelBuffer<Rgba8Pixel> {
    SharedPixelBuffer::clone_from_slice(i.as_raw(), i.width(), i.height())
}

/// The opened photo grows out of its place in the timeline, or goes back to it.
fn fly(s: &State, ui: &PhotosWindow, i: usize, into: bool) {
    if !timeline_shows(s) || ui.get_photo().size().width == 0 {
        return;
    }
    let Some(t) = s.layout.tiles.iter().find(|t| t.index == i) else {
        return;
    };
    let y = t.y - s.scroll;
    if y + t.h > 0.0 && y < ui.get_win_height() - ui.get_grid_top() {
        let (x, y) = (ui.get_grid_x() + t.x, ui.get_grid_top() + y);
        ui.invoke_fly(into, x, y, t.w, t.h);
    }
}

/// Leaving the viewer: the timeline shows the photo that was open, wherever the steps went.
fn come_back_to(s: &mut State, ui: &PhotosWindow, i: usize) {
    if !timeline_shows(s) {
        return;
    }
    if let Some(t) = s.layout.tiles.iter().find(|t| t.index == i) {
        let (top, h) = (t.y, t.h);
        let view_h = ui.get_win_height() - ui.get_grid_top();
        if top < s.scroll || top + h > s.scroll + view_h {
            let most = most_scroll(s, ui);
            s.scroll = (top + h / 2.0 - view_h / 2.0).clamp(0.0, most);
            ui.set_scroll_y(-s.scroll);
            show(s, ui);
        }
    }
    if ui.get_zoom() <= 1.0 {
        fly(s, ui, i, false);
    }
}

/// The file of the opened photo: here, or fetched from OneDrive now, saying how far it is. None:
/// it can't be had (that's said), or another photo was opened meanwhile.
fn fetched(path: PathBuf, opened: u64) -> Option<PathBuf> {
    if path.exists() {
        return Some(path);
    }
    let Some(far) = crate::online::far(&path) else {
        return Some(path);
    };
    let still = || CURRENT.load(Ordering::Relaxed) == opened;
    let tell = move |far: f32, problem: Option<String>| {
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                if s.view_gen == opened {
                    ui.set_v_fetched(far);
                    if let Some(p) = problem {
                        ui.set_v_problem(p.into());
                    }
                }
            });
        });
    };
    // (rushing past with an arrow key held down fetches nothing)
    std::thread::sleep(std::time::Duration::from_millis(150));
    if !still() {
        return None;
    }
    tell(0.0, None);
    let mut said = 0.0;
    let got = crate::online::file(&far, &mut |n| {
        if n - said >= 0.01 {
            said = n;
            tell(n, None);
        }
        still()
    });
    match got {
        Ok(file) => {
            tell(-1.0, None);
            if file.as_deref().is_some_and(save::editable) {
                let _ = slint::invoke_from_event_loop(move || {
                    with(|s, ui| {
                        if s.view_gen == opened && ui.get_v_problem().is_empty() {
                            ui.set_v_can_edit(true);
                        }
                    });
                });
            }
            file
        }
        Err(e) => {
            tell(-1.0, Some(e.words));
            None
        }
    }
}

/// Which kind of HDR a photo is; nothing for the others.
fn hdr_words(it: &Item) -> String {
    use crate::engine::metadata::Hdr;
    match it.hdr {
        Some(Hdr::GainMapJpeg) => tr!("HDR · ULTRA HDR (GAIN MAP)"),
        Some(Hdr::GainMapHeic) => tr!("HDR · APPLE GAIN MAP"),
        Some(Hdr::PqHlg) => tr!("HDR · PQ / HLG"),
        None => String::new(),
    }
}

/// The whole file of a photo that's only online is here: whether it's HDR, or moves, is in the
/// file, and the online list doesn't tell. Says how it may shine. Not on the window's thread.
fn look_inside(far: &Far, file: &std::path::Path, opened: u64) -> Option<Shine> {
    let m = crate::library::scan::read(file, false).ok()?;
    let new = Library::open(&library_file())
        .and_then(|l| l.tell_whole(far, &m))
        .ok()
        .flatten();
    let (hdr, moves) = (m.hdr, m.moves);
    let (say, room) = std::sync::mpsc::channel();
    let _ = slint::invoke_from_event_loop(move || {
        with(|s, ui| {
            if let Some(id) = new {
                for i in s.items.iter_mut().chain(&mut s.all) {
                    if i.id == id {
                        (i.hdr, i.moves) = (hdr, moves);
                    }
                }
                refresh_soon(s, ui);
            }
            let it = s.viewing.and_then(|i| s.items.get(i));
            if s.view_gen == opened
                && let Some(it) = it
            {
                ui.set_v_hdr(hdr_words(it).into());
                let known = ui.get_v_moves();
                ui.set_v_moves(it.moves || s.live.contains_key(&it.id));
                if !known && ui.get_v_moves() {
                    moves_by_itself(ui, opened);
                }
                let _ = say.send(shines(ui, it));
            }
        });
    });
    // (nothing comes when another one was opened)
    room.recv_timeout(std::time::Duration::from_secs(5)).ok()
}

/// The photo being viewed at its own size, for zooming in.
fn full_size(s: &State, ui: &PhotosWindow) {
    if let Some((it, file)) = viewed(s).filter(|v| !v.0.video) {
        // (as big as every graphics card takes)
        read_photo(file, s.view_gen, 8192, shines(ui, it));
    }
}

/// What's open in the viewer, and its file: one of the library's, or a file on its own.
fn viewed(s: &State) -> Option<(&Item, PathBuf)> {
    if let Some(l) = &s.loose {
        return Some((&l.item, l.file.clone()));
    }
    let it = s.items.get(s.viewing?)?;
    Some((it, s.roots.get(&it.account)?.join(&it.path)))
}

/// What this system lacks for a file: 0 nothing, else as `need_kind` counts.
fn missing(path: &std::path::Path) -> i32 {
    match need::kind(path) {
        Some(k) if path.exists() && !need::works(k) => k as i32 + 1,
        _ => 0,
    }
}

fn need_kind(n: i32) -> Option<need::Kind> {
    use need::Kind::{Avif, Heic, Video};
    // (the fourth is what `player::HEVC` asks for)
    #[cfg(windows)]
    if n == 4 {
        return Some(need::Kind::Hevc);
    }
    [Heic, Avif, Video]
        .get(usize::try_from(n - 1).ok()?)
        .copied()
}

/// Once the photos are there: says so when some of them can't be shown on this system, and how
/// many, with the way to fix it. Once each time Photos is opened, and in Options until it's fixed.
fn say_needs(s: &State) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let mut of = [0usize; 3];
    for i in &s.all {
        if let Some(k) = need::kind(std::path::Path::new(&i.path)) {
            of[k as usize] += 1;
        }
    }
    if of == [0; 3] || DONE.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        let lacks: Vec<(i32, usize)> = (1..=3)
            .map(|n| (n, of[n as usize - 1]))
            .filter(|&(n, count)| count > 0 && need_kind(n).is_some_and(|k| !need::works(k)))
            .collect();
        if lacks.is_empty() {
            return;
        }
        let paid = need::help(need::Kind::Heic).store;
        let _ = slint::invoke_from_event_loop(move || {
            with(|_, ui| {
                let row = |n: i32| Need {
                    kind: n,
                    name: match n {
                        1 => tr!("HEIC photos"),
                        2 => tr!("AVIF photos"),
                        _ => tr!("Videos"),
                    }
                    .into(),
                    paid: n == 1 && paid,
                };
                let count: usize = lacks.iter().map(|l| l.1).sum();
                let what = match (lacks[0].0, lacks.len()) {
                    (3, 1) => words::videos(count),
                    _ if lacks.iter().any(|l| l.0 == 3) => {
                        tr!("{} photos and videos", words::grouped(count))
                    }
                    _ => words::photos(count),
                };
                let text = tr!("{} can't be shown on this system yet", what);
                ui.set_needs(ModelRc::new(VecModel::from(
                    lacks.iter().map(|l| row(l.0)).collect::<Vec<_>>(),
                )));
                ui.set_need_note(text.clone().into());
                ui.set_note_undo(false);
                ui.set_note(text.into());
            });
        });
    });
}

/// Reads a photo off the window's thread and shows it, no side longer than `most`, if it's still
/// the one being viewed.
/// `room`: how far above white its light may go, for an HDR photo on a screen that can.
fn read_photo(path: PathBuf, opened: u64, most: u32, shine: Shine) {
    std::thread::spawn(move || {
        let far = (!path.exists())
            .then(|| crate::online::far(&path))
            .flatten();
        let Some(path) = fetched(path, opened) else {
            return;
        };
        let mut shine = shine;
        if let (None, Some(far)) = (shine.room, far) {
            shine = look_inside(&far, &path, opened).unwrap_or(shine);
        }
        // (one at a time, and only what's still being looked at: with an arrow key held down, the
        // photos rushed past would fill the memory)
        static READING: Mutex<()> = Mutex::new(());
        let _one = READING.lock().unwrap_or_else(|e| e.into_inner());
        if CURRENT.load(Ordering::Relaxed) != opened {
            return;
        }
        let Some((img, colours)) = thumbs::decode_with_colours(&path) else {
            let why = thumbs::why_not(&path);
            let missing = missing(&path);
            let _ = slint::invoke_from_event_loop(move || {
                with(|s, ui| {
                    if s.view_gen == opened {
                        ui.set_v_problem(why.into());
                        ui.set_v_need(missing);
                        ui.set_v_can_edit(false);
                    }
                });
            });
            return;
        };
        let img = if img.width() > most || img.height() > most {
            img.thumbnail(most, most)
        } else {
            img
        };
        // (kept in its own colours where the screen may have more of them)
        let own = colours
            .clone()
            .filter(|_| shine.wide)
            .map(|c| (img.clone(), c));
        let img = crate::engine::colours::to_srgb(img, colours.as_deref()).into_rgba8();
        let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
            img.as_raw(),
            img.width(),
            img.height(),
        );
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                // (the small one arriving after the full one must not take its place)
                let now = ui.get_photo().size();
                if s.view_gen == opened
                    && now.width.max(now.height) <= buf.width().max(buf.height())
                {
                    ui.set_photo(Image::from_rgba8(buf));
                }
            });
        });
        drop(img);
        read_light(&path, opened, most, shine, || own);
    });
}

/// What this screen can show of a photo beyond the ordinary.
#[derive(Clone, Copy)]
struct Shine {
    /// How far above white an HDR photo may go. None: it isn't one, or the screen can't.
    room: Option<f32>,
    /// More colours than sRGB has.
    wide: bool,
}

fn shines(ui: &PhotosWindow, it: &Item) -> Shine {
    Shine {
        room: (it.hdr.is_some() && !it.video)
            .then(|| crate::bright::room(ui))
            .flatten(),
        wide: !it.video && crate::bright::wide(ui),
    }
}

/// The viewed photo's light, put under the window. Not on the window's thread.
/// `own`: the photo in its own colours, and what they are.
fn read_light(
    path: &std::path::Path,
    opened: u64,
    most: u32,
    shine: Shine,
    own: impl FnOnce() -> Option<(image::DynamicImage, Vec<u8>)>,
) {
    use crate::engine::hdr;
    if CURRENT.load(Ordering::Relaxed) != opened {
        return;
    }
    // (6144: 150 MB in the desktop's hands, sharper than any screen)
    let most = most.min(6144);
    let light = shine
        .room
        .and_then(|room| hdr::read(path, most, room))
        // (one with nothing above white has nothing to add)
        .filter(|l| l.most > 1.02)
        .or_else(|| {
            let (img, colours) = shine.wide.then(own).flatten()?;
            hdr::wide(img, &colours, most)
        });
    let bright = light.as_ref().is_some_and(|l| l.most > 1.0);
    let sheet = light.and_then(|l| crate::bright::Sheet::of(&l));
    let _ = slint::invoke_from_event_loop(move || {
        with(|s, ui| {
            if s.view_gen != opened || !ui.get_viewing() {
                return;
            }
            // (none: what's there may be from the screen as it was before)
            let lit = sheet.is_some_and(|l| crate::bright::put(ui, &l));
            if lit || ui.get_light() {
                ui.set_bright(bright);
                ui.set_light(lit);
                ui.window().request_redraw();
            }
        });
    });
}

/// The screen changed, or how bright it is: the viewed photo's light is made to fit.
fn light_again(s: &State, ui: &PhotosWindow) {
    let Some((it, path)) = viewed(s) else {
        return;
    };
    // (a video's light is the desktop's to fit)
    if it.video {
        return;
    }
    let shine = shines(ui, it);
    if shine.room.is_none() && !shine.wide {
        ui.set_light(false);
        return;
    }
    let opened = s.view_gen;
    let most = if ui.get_zoom() > 1.0 { 8192 } else { 2560 };
    std::thread::spawn(move || {
        let kept = crate::online::far(&path).and_then(|f| crate::online::kept(&f));
        let path = kept.unwrap_or(path);
        read_light(&path, opened, most, shine, || {
            let (img, colours) = thumbs::decode_with_colours(&path)?;
            Some((img, colours?))
        });
    });
}

/// The items from one to another, whichever comes first, both included.
fn between(items: &[Item], from: i64, to: i64) -> Vec<i64> {
    let at = |id| items.iter().position(|i| i.id == id);
    match (at(from), at(to)) {
        (Some(a), Some(b)) => items[a.min(b)..=a.max(b)].iter().map(|i| i.id).collect(),
        // (the first one isn't shown any more, after a search say)
        (None, Some(b)) => vec![items[b].id],
        _ => Vec::new(),
    }
}

/// Shift: everything from the last one picked to this one, instead of what was picked or, with
/// Ctrl too, added to it. The start stays, so the next Shift+click goes from there again.
fn pick_to(s: &mut State, id: i64, add: bool) {
    let from = *s.picked_last.get_or_insert(id);
    let range = between(&s.items, from, id);
    if range.len() == 1 {
        s.picked_last = Some(id);
    }
    if !add {
        s.selected.clear();
    }
    s.selected.extend(range);
}

fn toggle(s: &mut State, id: i64) {
    s.picked_last = Some(id);
    if !s.selected.remove(&id) {
        s.selected.insert(id);
    }
}

/// Counts what's changed in the library from the window: a reading that began before is done again.
static KNOWN: AtomicU64 = AtomicU64::new(0);

fn known_changed() {
    crate::results::due();
    KNOWN.fetch_add(1, Ordering::AcqRel);
}

/// Reads the library again (at the start, and when a scan has saved more).
fn load() {
    load_then(|_, _| {});
}

/// Reads the library on a thread of its own, shows it, and then does what follows from it.
fn load_then(after: impl FnOnce(&mut State, &PhotosWindow) + Send + 'static) {
    let known = KNOWN.load(Ordering::Acquire);
    std::thread::spawn(move || {
        // (one after the other: what was read last is shown last)
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        // (busy for a moment: again. Never without knowing which photos are private)
        let read = (0..4).find_map(|n| {
            std::thread::sleep(std::time::Duration::from_millis(n * 300));
            let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).clone();
            Read::now(&shown).ok()
        });
        let _ = slint::invoke_from_event_loop(move || {
            if KNOWN.load(Ordering::Acquire) != known {
                return load_then(after);
            }
            match read {
                Some(read) => {
                    loaded(read);
                    // (new places too, on a map that's open)
                    with(|s, _| {
                        if s.view == 5 {
                            map_page::look(s);
                        }
                    });
                }
                // (what's shown stays)
                None => {
                    with(|s, _| s.loaded = true);
                }
            }
            with(after);
            name_places();
        });
    });
}

fn shown_now(s: &State) -> Shown {
    let skip = |a: &String| s.skip.get(a).cloned().unwrap_or_default();
    s.roots.keys().map(|a| (a.clone(), skip(a))).collect()
}

/// Everywhere a photo is: itself, and the same one in other accounts.
fn everywhere<'a>(s: &'a State, i: &'a Item) -> impl Iterator<Item = &'a Item> {
    std::iter::once(i).chain(s.doubles.get(&i.id).into_iter().flatten())
}

/// Do photos of more than one account or folder show?
fn several(s: &State) -> bool {
    let mut all = s.all.iter().flat_map(|i| everywhere(s, i));
    let first = all.next().map(|i| i.account.as_str());
    all.any(|i| Some(i.account.as_str()) != first)
}

/// What's read from the library to show it.
struct Read {
    towns: HashMap<i64, String>,
    placed: HashMap<i64, Placed>,
    hearts: HashSet<i64>,
    marks: crate::library::marks::Marks,
    albums: Vec<Album>,
    people: Vec<Person>,
    stacked: (HashSet<i64>, HashSet<i64>),
    private: HashSet<i64>,
    items: Vec<Item>,
    doubles: HashMap<i64, i64>,
}

/// The accounts and folders that are shown, and what's left out of them.
type Shown = std::collections::BTreeMap<String, Vec<String>>;

/// As they are now, for the threads that read the library.
static SHOWN: Mutex<Shown> = Mutex::new(Shown::new());

fn is_shown(of: &Shown, i: &Item) -> bool {
    of.get(&i.account)
        .is_some_and(|skip| !sources::is_out(skip, &i.path))
}

impl Read {
    fn now(shown: &Shown) -> rusqlite::Result<Self> {
        let l = Library::open(&library_file())?;
        // (only photos of accounts there are now: a hidden or removed one's stay out of sight)
        let mut items = l.timeline()?;
        items.retain(|i| is_shown(shown, i));
        if let Err(e) = l.tell_kinds() {
            crate::note!("what kind of photos they are can't be told: {e}");
        }
        let doubles = crate::library::twins::find(&items);
        l.twins_agree(&doubles, &items)?;
        crate::library::twins::hide(doubles.keys().copied().collect());
        Ok(Read {
            towns: towns(&l),
            placed: placed(&l),
            hearts: l.hearts()?,
            marks: l.marks()?,
            albums: l.albums()?,
            people: l.people()?,
            stacked: l.stacked()?,
            items,
            doubles,
            // (last: one that was hidden while the others were read is known)
            private: l.private()?,
        })
    }
}

fn loaded(read: Read) {
    let Read {
        towns,
        placed,
        hearts,
        marks,
        albums,
        mut people,
        stacked,
        private,
        items,
        doubles,
    } = read;
    with(|s, ui| {
        s.loaded = true;
        s.hearts = hearts;
        s.marks = marks;
        s.albums = albums;
        if s.album
            .is_some_and(|a| a > 0 && !s.albums.iter().any(|x| x.id == a))
        {
            s.album = None;
            s.person = None;
        }
        s.towns = towns;
        s.placed = placed;
        // (what's shown may have changed since it was read)
        let shown = shown_now(s);
        let (mut items, mut same) = (items, HashMap::new());
        items.retain(|i| is_shown(&shown, i));
        if !doubles.is_empty() {
            let there: HashSet<i64> = items.iter().map(|i| i.id).collect();
            let of = |i: &Item| doubles.get(&i.id).filter(|o| there.contains(o));
            let (twins, rest): (Vec<Item>, Vec<Item>) =
                items.into_iter().partition(|i| of(i).is_some());
            for t in twins {
                let first = doubles[&t.id];
                same.entry(first).or_insert_with(Vec::new).push(t);
            }
            items = rest;
        }
        s.doubles = same;
        s.shown = items.iter().map(|i| i.id).collect();
        only_shown(&mut people, &s.shown, &private);
        now_people(s, people);
        s.all = private_place::sift(s, private, items);
        s.stacks.chosen(stacked);
        settle(s, ui);
    });
}

/// The photos there are now are new, or others: everything made from them is made again.
fn settle(s: &mut State, ui: &PhotosWindow) {
    {
        let live = crate::together::live(&s.all);
        s.live.clear();
        if !live.is_empty() {
            let of: HashMap<i64, i64> = live.into_iter().map(|(p, v)| (v, p)).collect();
            let (videos, rest) = std::mem::take(&mut s.all)
                .into_iter()
                .partition(|i| of.contains_key(&i.id));
            s.all = rest;
            let videos: Vec<Item> = videos;
            s.live = videos.into_iter().map(|v| (of[&v.id], v)).collect();
        }
        stacked::restack(s);
        // (a folder being looked at that isn't in Photos any more: back to everything)
        let gone = |account: &str, prefix: &str| {
            !s.roots.contains_key(account)
                || s.skip
                    .get(account)
                    .is_some_and(|k| sources::is_out(k, prefix))
        };
        if s.filter.as_ref().is_some_and(|(a, p)| gone(a, p)) {
            s.filter = None;
        }
        if s.only.as_ref().is_some_and(|a| gone(a, "")) {
            s.only = None;
        }
        if s.browse.0.as_ref().is_some_and(|a| gone(a, &s.browse.1)) {
            s.browse = (None, String::new());
        }
        forget_texts(s);
        // (only of what's shown: never a photo of an account that's turned off)
        s.today = Local::now().date_naive();
        find_memories(s);
        let on_a_folder = s.items_of.is_some();
        apply_filter(s);
        if on_a_folder && s.items_of.is_none() {
            s.scroll = s.moments_at.clamp(0.0, most_scroll(s, ui));
            ui.set_scroll_y(-s.scroll);
        }
        // (the photo being viewed is gone: back to the timeline)
        if s.viewing.is_none() && s.loose.is_none() && ui.get_viewing() {
            s.view_gen += 1;
            CURRENT.store(s.view_gen, Ordering::Relaxed);
            ui.set_viewing(false);
            ui.set_light(false);
            crate::player::close(ui);
            if s.lot.is_some() {
                copies_page::looked(s, ui);
            }
        }
        // (who's in it may have been taken back)
        if let Some(id) = s.viewing.and_then(|i| s.items.get(i)).map(|i| i.id) {
            show_faces_here(s, ui, id);
        }
        folders(s, ui);
        albums::shelves(s);
        show(s, ui);
        find_people(s);
        content_page::look(s);
        reading_page::look(s);
        copies_page::still_there(s, ui);
        tidy::refresh(s, ui);
        open_asked(s, ui);
    }
}

/// Shows the photo or folder Photos was started with, once the library has it.
fn open_asked(s: &mut State, ui: &PhotosWindow) {
    let Some(path) = s.to_open.clone() else {
        return;
    };
    // (a folder inside another one that was added too: the inner one's)
    let place = s
        .roots
        .iter()
        .filter_map(|(a, r)| {
            let real = crate::storage::real(r);
            Some((a.clone(), path.strip_prefix(real).ok()?.to_path_buf()))
        })
        .min_by_key(|p| p.1.as_os_str().len());
    let Some((account, rel)) = place else {
        // (from anywhere else: looked at, and not kept)
        if path.is_file() {
            loose::show(ui, path, None);
            s.to_open = None;
        }
        return;
    };
    let rel = rel.to_string_lossy().into_owned();
    if path.is_dir() {
        let prefix = if rel.is_empty() {
            rel
        } else {
            format!("{rel}/")
        };
        let any = |i: &Item| {
            let mut all = everywhere(s, i);
            all.any(|c| c.account == account && c.path.starts_with(&prefix))
        };
        if s.all.iter().any(any) {
            s.to_open = None;
            timeline_of(s, ui, account, prefix, false);
        }
    } else if let Some(i) = s.items.iter().position(|i| {
        let is = |i: &Item| everywhere(s, i).any(|c| c.account == account && c.path == rel);
        is(i) || s.live.get(&i.id).is_some_and(is)
    }) {
        s.to_open = None;
        open(s, ui, i);
    } else if let Some(i) = s
        .all
        .iter()
        .position(|i| i.account == account && i.path == rel)
        && stacked::open_hidden(s, ui, s.all[i].id)
    {
        s.to_open = None;
    } else if let Some(i) = loose::in_timeline(s, ui, &account, &rel) {
        s.to_open = None;
        open(s, ui, i);
    } else if let Some(id) = (s.all.iter())
        .find(|i| everywhere(s, i).any(|c| c.account == account && c.path == rel))
        .map(|i| i.id)
    {
        // (left out of the timeline)
        s.to_open = None;
        copies_page::look(s, ui, HashSet::from([id]), Some(id));
    } else if path.is_file() {
        // (not found by the scan yet, or left out)
        loose::take_in(s, ui, path, account, rel);
        s.to_open = None;
    }
}

/// The folder a file is in, as the filter wants it: "Trips/North/", or "" at the top.
fn name_in(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folder_of(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..=i])
}

fn pick_ground(s: &mut State, ui: &PhotosWindow, to: Background) {
    let works = s.blur.as_mut().is_some_and(|b| b.works());
    s.ground = to;
    let mut st = crate::settings::load();
    st.background = to;
    st.glass_picked = to == Background::Glass;
    crate::settings::save(&st);
    ground(s, ui);
    backdrop_now(s, ui);
    if to == Background::Glass && !works {
        look_for_blur(true);
    }
}

/// One folder's photos (and its subfolders', unless `only_here`) as a timeline, from the top. The
/// viewer, any search and the filter are left first, or they'd hide part of it.
fn timeline_of(s: &mut State, ui: &PhotosWindow, account: String, prefix: String, only_here: bool) {
    s.filter = Some((account, prefix));
    s.album = None;
    s.person = None;
    s.only_here = only_here;
    from_the_top(s, ui);
}

/// The timeline of what's now chosen, with everything else that could hide part of it off.
fn from_the_top(s: &mut State, ui: &PhotosWindow) {
    ui.global::<C>().set_on(false);
    s.page.changing = None;
    s.kind = 0;
    s.stars = 0;
    s.category = 0;
    s.only = None;
    s.query.clear();
    ui.set_search_text("".into());
    (s.viewing, s.loose) = (None, None);
    s.view_gen += 1;
    CURRENT.store(s.view_gen, Ordering::Relaxed);
    ui.set_viewing(false);
    ui.set_light(false);
    crate::player::close(ui);
    s.scale = 0;
    s.view = 0;
    apply_filter(s);
    ui.set_scroll_y(0.0);
    s.scroll = 0.0;
    show(s, ui);
}

/// Goes up each time the search's texts are asked for, or aren't right any more.
static TEXTS: AtomicU64 = AtomicU64::new(0);

/// They're worked out again when they're needed; what's on its way is of before.
fn forget_texts(s: &mut State) {
    TEXTS.fetch_add(1, Ordering::AcqRel);
    s.texts.clear();
}

/// Works out what each item can be found by, on a thread of its own; the search goes on when it's
/// there. (A big library takes a moment, once.)
fn find_texts(s: &State) {
    let ask = TEXTS.fetch_add(1, Ordering::AcqRel) + 1;
    let mut names: HashMap<i64, String> = HashMap::new();
    for p in s.people.iter().filter(|p| !p.name.is_empty()) {
        for i in &p.items {
            let n = names.entry(*i).or_default();
            n.push('\n');
            n.push_str(&p.name);
        }
    }
    for (i, t) in &s.marks.tags {
        let n = names.entry(*i).or_default();
        for t in t {
            n.push('\n');
            n.push_str(t);
        }
    }
    let (all, accounts) = (s.all.clone(), s.names.clone());
    std::thread::spawn(move || {
        let texts = search_texts(&all, &names, &accounts);
        let _ = slint::invoke_from_event_loop(move || {
            if TEXTS.load(Ordering::Acquire) != ask {
                return;
            }
            with(|s, ui| {
                s.texts = texts;
                albums::shelves(s);
                apply_filter(s);
                show(s, ui);
            });
        });
    });
}

fn search_texts(
    all: &[Item],
    names: &HashMap<i64, String>,
    accounts: &HashMap<String, String>,
) -> HashMap<i64, String> {
    let lib = Library::open(&library_file()).ok();
    let lib = lib.as_ref();
    let cameras = lib.and_then(|l| l.cameras().ok()).unwrap_or_default();
    let taken = lib.and_then(|l| l.coordinates().ok()).unwrap_or_default();
    let spots = lib.and_then(|l| l.spots().ok()).unwrap_or_default();
    all.iter()
        .map(|i| {
            let places = taken
                .get(&i.id)
                .and_then(|&(lat, lon)| spots.get(&crate::places::spot(lat, lon)))
                .map(|n| format!("{}\n{}", n.words, n.exact_words))
                .unwrap_or_default()
                + names.get(&i.id).map_or("", String::as_str);
            let text = crate::search::text(
                &i.path,
                accounts.get(&i.account).map_or("", String::as_str),
                cameras.get(&i.id).map_or("", String::as_str),
                &places,
                &local_time(i.when),
                i.video,
                i.hdr.is_some(),
            );
            (i.id, text)
        })
        .collect()
}

/// The timeline's items: everything, or one folder's (and its subfolders'), and of those what the
/// search finds. The photo being viewed and the picked ones stay so only while they're in it.
/// The accounts and folders the filter offers, in order.
fn sources_by_name(s: &State) -> Vec<(String, String)> {
    let mut v: Vec<_> = s.names.clone().into_iter().collect();
    v.sort_by_key(|(id, n)| (n.to_lowercase(), id.clone()));
    v
}

/// After the filter changed: from the top.
fn filtered(s: &mut State, ui: &PhotosWindow) {
    apply_filter(s);
    ui.set_scroll_y(0.0);
    s.scroll = 0.0;
    show(s, ui);
    ui.invoke_stacks_to(0);
}

/// The stacks for the months, or the years, newest first. Their `prefix` is the month or year.
fn groups(months: &[(i32, u64, u64, usize)], items: &[Item], years: bool) -> Vec<FolderEntry> {
    let mut out: Vec<FolderEntry> = Vec::new();
    for (k, &(m, photos, videos, first)) in months.iter().enumerate() {
        let year = m.div_euclid(12);
        let key = if years { year } else { m }.to_string();
        if out.last().is_none_or(|g| g.prefix != key) {
            out.push(FolderEntry {
                account: String::new(),
                prefix: key,
                name: if years {
                    year.to_string()
                } else {
                    words::month_year(m.rem_euclid(12) as u32, year)
                },
                photos: 0,
                videos: 0,
                samples: Vec::new(),
                here: false,
            });
        }
        let Some(g) = out.last_mut() else { continue };
        g.photos += photos;
        g.videos += videos;
        // (a year's pictures come from different months)
        let end = months.get(k + 1).map_or(items.len(), |n| n.3);
        let most = if years { 1 } else { 3 };
        let room = 3 - g.samples.len();
        g.samples
            .extend(items[first..end].iter().take(most.min(room)).map(|i| i.id));
    }
    out
}

/// A stack was clicked: a year goes to its months, a month to its photos.
fn open_group(s: &mut State, ui: &PhotosWindow, i: usize) {
    let Some(key) = s.groups.get(i).and_then(|g| g.prefix.parse::<i32>().ok()) else {
        return;
    };
    if s.scale == 2 {
        s.scale = 1;
        show(s, ui);
        let of = |g: &FolderEntry| g.prefix.parse::<i32>().map(|m| m.div_euclid(12));
        let i = s.groups.iter().position(|g| of(g) == Ok(key));
        ui.invoke_stacks_to(i.unwrap_or(0) as i32);
        return;
    }
    s.scale = 0;
    let first = s.months.iter().find(|m| m.0 == key).map_or(0, |m| m.3);
    let y = s.layout.tiles.iter().find(|t| t.index >= first);
    let top = y.map_or(0.0, |t| (t.y - 30.0).max(0.0));
    s.scroll = top;
    show(s, ui);
    ui.set_scroll_y(-top);
}

/// On the Folders page, in a folder with photos of its own: that folder. They're a timeline there,
/// under its subfolders.
fn folder_page(s: &State) -> Option<(String, String)> {
    let here = s.folders.last().is_some_and(|f| f.here);
    let account = s.browse.0.clone().filter(|_| s.view == 2 && here)?;
    Some((account, s.browse.1.clone()))
}

fn timeline_shows(s: &State) -> bool {
    (s.view == 0 && s.scale == 0) || folder_page(s).is_some()
}

/// The room the subfolders take above a folder's own photos (as app.slint lays them out), with the
/// line between them.
fn room_for_folders(s: &State) -> f32 {
    if folder_page(s).is_none() {
        return 0.0;
    }
    room_for(s.folders.iter().filter(|f| !f.here).count(), s.width)
}

fn room_for(folders: usize, width: f32) -> f32 {
    if folders == 0 {
        return 20.0;
    }
    folders.div_ceil(beside(width)) as f32 * 280.0 + 68.0
}

/// How many subfolders are beside each other there (as app.slint has it).
fn beside(width: f32) -> usize {
    ((width - 20.0) / 296.0).floor().max(1.0) as usize
}

/// The timeline's items are those of the page that's shown: a folder's own on the Folders page, else
/// what Moments has. Each keeps its place.
fn items_of_page(s: &mut State, ui: &PhotosWindow) {
    let page = folder_page(s);
    if page != s.items_of {
        apply_filter(s);
        let to = if page.is_none() { s.moments_at } else { 0.0 };
        s.scroll = to.clamp(0.0, most_scroll(s, ui));
    } else if s.room_above != room_for_folders(s) {
        relayout(s);
        s.scroll = s.scroll.min(most_scroll(s, ui));
    } else {
        return;
    }
    ui.set_content_height(s.layout.height + 140.0);
    ui.set_scroll_y(-s.scroll);
}

fn apply_filter(s: &mut State) {
    let viewed = s.viewing.and_then(|i| s.items.get(i)).map(|i| i.id);
    if s.album.is_some_and(|a| a > 0) {
        albums::fill(s);
    }
    let page = folder_page(s);
    // (all of the folder's own: Moments' filter isn't the Folders page's)
    let rule = if page.is_some() {
        Rule {
            folder: page.clone(),
            only_here: true,
            ..Rule::default()
        }
    } else {
        Rule {
            query: s.query.clone(),
            kind: s.kind,
            stars: s.stars,
            category: s.category,
            only: s.only.clone(),
            folder: s.filter.clone(),
            only_here: s.only_here,
            person: s.person,
        }
    };
    if s.items_of.is_none() && page.is_some() {
        s.moments_at = s.scroll;
    }
    s.items_of = page;
    if !crate::search::words(&rule.query).is_empty() {
        if s.texts.is_empty() && !s.all.is_empty() {
            find_texts(s);
        } else {
            content_page::ask(s, &rule.query, true);
        }
    }
    let of = match s.album.filter(|_| s.items_of.is_none()) {
        None | Some(ON_PRIVATE) => None,
        Some(0) => Some(s.hearts.clone()),
        Some(ON_THIS_DAY) => Some(s.memory_open.items.clone()),
        Some(ON_THE_MAP) => Some(s.atlas.inside.clone()),
        Some(ON_RECEIPTS) => Some(s.reading.receipts().clone()),
        Some(a) => Some(albums::photos_of(s, a)),
    };
    s.items = albums::fitting(s, &rule)
        .into_iter()
        .filter(|i| of.as_ref().is_none_or(|o| o.contains(&i.id)))
        .filter(|i| tidy::in_timeline(s, i))
        .cloned()
        .collect();
    stacked::fold(s);
    // (duplicates being looked at: only those, whatever the photos under them are)
    match &s.lot {
        Some(lot) if viewed.is_some() => {
            s.items = s
                .all
                .iter()
                .filter(|i| lot.contains(&i.id))
                .cloned()
                .collect();
        }
        _ => s.lot = None,
    }
    s.viewing = viewed.and_then(|id| s.items.iter().position(|i| i.id == id));
    if !s.selected.is_empty() && s.lot.is_none() {
        let here: HashSet<i64> = s.items.iter().map(|i| i.id).collect();
        s.selected.retain(|id| here.contains(id));
    }
    {
        let mut months: Vec<(i32, u64, u64, usize)> = Vec::new();
        for (i, it) in s.items.iter().enumerate() {
            let k = month_key(it.when);
            match months.last_mut() {
                Some(m) if m.0 == k => {
                    if it.video {
                        m.2 += 1
                    } else {
                        m.1 += 1
                    }
                }
                _ => months.push((k, u64::from(!it.video), u64::from(it.video), i)),
            }
        }
        s.months = months;
        relayout(s);
    }
}

/// The Folders view: the subfolders of the one being browsed, each with its count and newest
/// pictures; last, the photos directly in it, if any.
fn folders(s: &mut State, ui: &PhotosWindow) {
    let (acc, prefix) = s.browse.clone();
    let mut out: Vec<FolderEntry> = Vec::new();
    match &acc {
        None => {
            for (id, name) in &s.names {
                let mut e = FolderEntry {
                    account: id.clone(),
                    prefix: String::new(),
                    name: name.clone(),
                    photos: 0,
                    videos: 0,
                    samples: Vec::new(),
                    here: false,
                };
                let in_it = |i: &&Item| everywhere(s, i).any(|c| &c.account == id);
                for it in s.all.iter().filter(in_it) {
                    if it.video {
                        e.videos += 1
                    } else {
                        e.photos += 1
                    }
                    if e.samples.len() < 3 {
                        e.samples.push(it.id);
                    }
                }
                if e.photos + e.videos > 0 {
                    out.push(e);
                }
            }
            out.sort_by_key(|f| f.name.to_lowercase());
        }
        Some(acc) => {
            let mut here = FolderEntry {
                account: acc.clone(),
                prefix: prefix.clone(),
                name: String::new(),
                photos: 0,
                videos: 0,
                samples: Vec::new(),
                here: true,
            };
            let mut index: HashMap<String, usize> = HashMap::new();
            for (it, at) in s
                .all
                .iter()
                .flat_map(|i| everywhere(s, i).map(move |c| (i, c)))
                .filter(|(_, c)| &c.account == acc && c.path.starts_with(prefix.as_str()))
            {
                let rest = &at.path[prefix.len()..];
                let e = match rest.split_once('/') {
                    None => &mut here,
                    Some((child, _)) => {
                        let k = *index.entry(child.to_string()).or_insert_with(|| {
                            out.push(FolderEntry {
                                account: acc.clone(),
                                prefix: format!("{prefix}{child}/"),
                                name: child.to_string(),
                                photos: 0,
                                videos: 0,
                                samples: Vec::new(),
                                here: false,
                            });
                            out.len() - 1
                        });
                        &mut out[k]
                    }
                };
                if it.video {
                    e.videos += 1
                } else {
                    e.photos += 1
                }
                if e.samples.len() < 3 {
                    e.samples.push(it.id);
                }
            }
            if here.photos + here.videos > 0 {
                out.push(here);
            }
            // (the folder's own photos last: they're under its subfolders)
            out.sort_by_key(|f| (f.here, f.name.to_lowercase()));
        }
    }
    // (only one account has photos: no point showing a list of one)
    if acc.is_none() && out.len() == 1 {
        s.browse = (Some(out[0].account.clone()), String::new());
        return folders(s, ui);
    }
    s.folders = out;
    // (in another folder nothing is picked)
    let there: HashSet<FolderKey> = s.folders.iter().map(FolderEntry::key).collect();
    s.folder_picks.retain(|k| there.contains(k));
    let mut crumbs = vec![tr!("FOLDERS")];
    if let Some(a) = &acc
        && several(s)
    {
        crumbs.push(words::caps(s.names.get(a).map_or("", String::as_str)));
    }
    crumbs.extend(
        prefix
            .split('/')
            .filter(|p| !p.is_empty())
            .map(str::to_uppercase),
    );
    ui.set_crumbs(ModelRc::new(VecModel::from(
        crumbs
            .into_iter()
            .map(Into::into)
            .collect::<Vec<slint::SharedString>>(),
    )));
    let (p, v): (u64, u64) = s
        .folders
        .iter()
        .fold((0, 0), |a, f| (a.0 + f.photos, a.1 + f.videos));
    let n = s.folders.iter().filter(|f| !f.here).count();
    let counted = words::counted(p, v);
    let info = if n == 0 && p + v > 0 {
        counted
    } else {
        format!("{} · {counted}", tr!("{n} FOLDER" | "{n} FOLDERS" % n))
    };
    ui.set_folder_info(info.into());
}

/// The folder stacks' pictures, from the thumbnails made so far (and asks for the missing ones).
fn show_folders(s: &mut State, ui: &PhotosWindow) {
    let mut wanted = Vec::new();
    if s.view == 4 {
        return show_bin(s, ui);
    }
    if s.view == 3 {
        return show_people(s, ui);
    }
    if s.view == 5 {
        ui.set_folders(ModelRc::default());
        return map_page::show(s, ui);
    }
    let of = match s.view {
        0 => &s.groups,
        1 => &s.shelves,
        _ => &s.folders,
    };
    let list: Vec<Folder> = of
        .iter()
        .filter(|f| s.view != 2 || !f.here)
        .map(|f| {
            let mut img = |k: usize| {
                let Some(&id) = f.samples.get(k) else {
                    return Image::default();
                };
                if let Some(i) = s.images.get(&id) {
                    return i.clone();
                }
                if !s.asked.contains(&id)
                    && let Some(it) = s.all.iter().find(|i| i.id == id)
                    && let Some(root) = s.roots.get(&it.account)
                {
                    wanted.push((id, root.join(&it.path)));
                }
                Image::default()
            };
            Folder {
                name: f.name.clone().into(),
                count: if s.view == 1 {
                    albums::about(s, f)
                } else {
                    words::counted(f.photos, f.videos)
                }
                .into(),
                a: img(0),
                b: img(1),
                c: img(2),
                n: f.samples.len() as i32,
                here: f.here,
                sel: s.view == 2 && s.folder_picks.contains(&f.key()),
            }
        })
        .collect();
    ui.set_folders(ModelRc::new(VecModel::from(list)));
    ui.set_folders_picked(if s.view == 2 {
        s.folder_picks.len() as i32
    } else {
        0
    });
    if !wanted.is_empty() {
        let (q, cv) = &*s.queue;
        let mut q = q.lock().unwrap();
        for w in wanted.into_iter().rev() {
            s.asked.insert(w.0);
            q.push(w);
        }
        cv.notify_all();
    }
}

/// The accounts in Photos (OneDrive and Nextcloud), by name.
fn onedrives(s: &State) -> Vec<(String, String)> {
    sources_by_name(s)
        .into_iter()
        .filter(|(id, _)| sources::added_folder(id).is_none())
        .collect()
}

/// An account's recycle bin on the web. (Work and school ones are asked where theirs is.)
fn bin_page(account: &str) -> String {
    use drivedeck_core::{core::ClientConfig, graph, nextcloud};
    if let Some(a) = nextcloud::account(account) {
        return a.bin_page();
    }
    let drive = ClientConfig::load(std::path::Path::new(account))
        .get("drive_id")
        .filter(|d| !d.is_empty())
        .map(|d| d.to_string());
    let at = crate::storage::onedrive::sign_in_of(account).unwrap_or_else(|| account.into());
    graph::token(&at)
        .and_then(|t| graph::web_page(&t, drive.as_deref(), graph::WebPage::RecycleBin))
        .unwrap_or_else(|_| "https://onedrive.live.com/?v=recyclebin".into())
}

/// Looks in the trash again, off the window's thread.
fn look_in_bin(s: &State) {
    let mut roots: Vec<(String, PathBuf)> = s.roots.clone().into_iter().collect();
    // (a folder inside another: the inner one's)
    roots.sort_by_key(|r| std::cmp::Reverse(r.1.as_os_str().len()));
    std::thread::spawn(move || {
        let places: Vec<PathBuf> = roots.iter().map(|r| r.1.clone()).collect();
        let Ok(private) = Library::open(&library_file()).and_then(|l| l.private_in_bin()) else {
            return;
        };
        let mut all: Vec<Binned> = files::trashed(&places, &files::home_trash())
            .into_iter()
            .filter(|(t, _)| {
                use crate::engine::file_types::{is_supported_picture, is_supported_video};
                // (what's in the bin is under another name, with the same end)
                is_supported_picture(&t.original)
                    || is_supported_video(&t.original)
                        && !crate::engine::file_types::is_code(&t.file)
            })
            .filter_map(|(trashed, when)| {
                use std::hash::{DefaultHasher, Hash, Hasher};
                let (account, root) = roots
                    .iter()
                    .find(|r| trashed.original.starts_with(&r.1))?
                    .clone();
                let path = trashed.original.strip_prefix(&root).ok()?;
                let path = crate::storage::key(path);
                if private.contains(&(account.clone(), path.clone())) {
                    return None;
                }
                let mut h = DefaultHasher::new();
                trashed.file.hash(&mut h);
                when.hash(&mut h);
                Some(Binned {
                    id: -1 - (h.finish() >> 2) as i64,
                    account,
                    root,
                    path,
                    lies: Lies::Here(trashed),
                    when,
                })
            })
            .collect();
        // (deleted here, it's in both: the one here needs no asking)
        let here: HashSet<(String, String)> = all
            .iter()
            .map(|b| (b.account.clone(), b.path.clone()))
            .collect();
        all.extend(
            bin_online(&roots)
                .into_iter()
                .filter(|b| !here.contains(&(b.account.clone(), b.path.clone()))),
        );
        all.sort_by_key(|b| std::cmp::Reverse(b.when));
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                s.bin = all;
                s.bin_page = Rc::default();
                if s.view == 4 {
                    show(s, ui);
                }
            });
        });
    });
}

/// What OneDrive's recycle bins have, where apps can get it back out.
fn bin_online(roots: &[(String, PathBuf)]) -> Vec<Binned> {
    let Ok(lib) = Library::open(&library_file()) else {
        return Vec::new();
    };
    if !crate::settings::online() {
        return Vec::new();
    }
    roots
        .iter()
        .filter(|(a, _)| sources::added_folder(a).is_none() && crate::online::can_restore(a))
        .flat_map(|(a, root)| {
            let found = lib.in_cloud_bin(a).unwrap_or_default();
            found.into_iter().map(|b| (root.clone(), b))
        })
        .map(|(root, b)| {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut h = DefaultHasher::new();
            (&b.far.account, &b.far.id, b.gone).hash(&mut h);
            let picture = b
                .folder
                .is_none()
                .then(|| crate::online::picture_in_bin(&b.far, &root.join(&b.path)))
                .flatten();
            Binned {
                id: -1 - (h.finish() >> 2) as i64,
                account: b.far.account.clone(),
                root,
                path: b.path,
                lies: Lies::Online(b.far, b.folder, picture),
                when: chrono::DateTime::from_timestamp(b.gone, 0)
                    .map(|t| t.with_timezone(&Local).naive_local()),
            }
        })
        .collect()
}

/// "TODAY", "YESTERDAY", "12 DAYS AGO".
fn ago(when: chrono::NaiveDateTime, now: chrono::NaiveDateTime) -> String {
    match (now.date() - when.date()).num_days() {
        ..=0 => tr!("TODAY"),
        1 => tr!("YESTERDAY"),
        n => tr!("{n} DAY AGO" | "{n} DAYS AGO" % n),
    }
}

fn show_bin(s: &mut State, ui: &PhotosWindow) {
    if s.bin_page.row_count() != s.bin.len() {
        let now = Local::now().naive_local();
        let row = |b: &Binned| {
            let mut says: Vec<String> = Vec::new();
            says.extend(b.when.map(|w| tr!("DELETED {}", ago(w, now))));
            if let Lies::Online(_, folder, _) = &b.lies {
                says.extend(folder.map(|f| words::counted(f.photos as u64, f.videos as u64)));
                let on = crate::storage::said_of(&b.account, "OneDrive".into());
                says.push(on.to_uppercase());
            }
            Folder {
                name: name_in(&b.path).into(),
                count: says.join(" · ").into(),
                here: matches!(b.lies, Lies::Online(..)),
                n: match b.lies {
                    Lies::Online(_, Some(_), _) => 3,
                    _ => 1,
                },
                ..Folder::default()
            }
        };
        s.bin_page = Rc::new(VecModel::from(s.bin.iter().map(row).collect::<Vec<_>>()));
        s.bin_near.clear();
    }
    let online = |b: &&Binned| matches!(b.lies, Lies::Online(..));
    ui.set_bin_online(s.bin.iter().filter(online).count() as i32);
    ui.set_folders(s.bin_page.clone().into());
    bin_pictures(s);
}

/// The pictures of what's near the screen: put on the page, or asked for; the others are let go of.
fn bin_pictures(s: &mut State) {
    let (y, h, cols) = s.bin_screen;
    let cols = cols.max(1);
    // (as tall as ui/app.slint makes a row)
    let row = |y: f32| (y / 280.0).floor().max(0.0) as usize;
    let last = s.bin.len().min((row(y + 2.0 * h) + 1) * cols);
    let first = (row(y - h) * cols).min(last);
    let (mut wanted, mut kept, mut near) = (Vec::new(), Vec::new(), HashSet::new());
    let before = std::mem::take(&mut s.bin_near);
    for (k, b) in s.bin.iter().enumerate() {
        if !(first..last).contains(&k) {
            if before.contains(&b.id)
                && let Some(mut f) = s.bin_page.row_data(k)
            {
                f.a = Image::default();
                s.bin_page.set_row_data(k, f);
            }
            continue;
        }
        near.insert(b.id);
        if let Some(img) = s.images.get(&b.id) {
            if let Some(mut f) = s.bin_page.row_data(k)
                && f.a.size().width == 0
            {
                f.a = img.clone();
                s.bin_page.set_row_data(k, f);
            }
        } else if s.asked.insert(b.id) {
            match &b.lies {
                Lies::Here(t) => wanted.push((b.id, t.file.clone())),
                Lies::Online(_, _, Some(p)) => kept.push((b.id, p.clone())),
                Lies::Online(..) => {}
            }
        }
    }
    s.bin_near = near;
    if !kept.is_empty() {
        std::thread::spawn(move || {
            for (id, file) in kept {
                if let Ok(img) = image::open(&file) {
                    preview_ready(id, img.thumbnail(512, 512).to_rgba8());
                }
            }
        });
    }
    let (q, cv) = &*s.queue;
    q.lock().unwrap().extend(wanted.into_iter().rev());
    cv.notify_all();
}

/// Puts deleted photos back where they were: one by its place on the page, or -1 for all shown.
fn put_back(s: &mut State, ui: &PhotosWindow, i: i32) {
    if still_busy(ui) {
        return;
    }
    let (mut here, mut far) = (Vec::new(), Vec::new());
    for (k, b) in s.bin.iter().enumerate() {
        if i >= 0 && k != i as usize {
            continue;
        }
        let target = Target {
            account: b.account.clone(),
            root: b.root.clone(),
            path: b.path.clone(),
        };
        match &b.lies {
            Lies::Here(t) => here.push((target, t.clone())),
            Lies::Online(f, ..) => far.push((target, f.clone())),
        }
    }
    if here.is_empty() && far.is_empty() {
        return;
    }
    let change = if far.is_empty() {
        Change::Deleted(here)
    } else {
        Change::DeletedOnline(here, far)
    };
    // (what can't stays on this page: nothing to keep for Ctrl+Z)
    take_back(ui, change, false);
}

/// Counts the changes made here: a scan that was listing files meanwhile saw them as they were.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// The scan: whether one is running, and what it should look at next instead.
static SCAN: Mutex<(bool, Option<Vec<Source>>)> = Mutex::new((false, None));

/// `noticed`: something changed in the folders (`crate::watch`), so there's nothing to show unless
/// something is found.
fn scan_in_background(mut sources: Vec<Source>, mut noticed: bool) {
    let mut scan = SCAN.lock().unwrap_or_else(|e| e.into_inner());
    if scan.0 {
        // (one at a time: the running one goes on with these)
        scan.1 = Some(sources);
        return;
    }
    scan.0 = true;
    drop(scan);
    std::thread::spawn(move || {
        let lib = Library::open(&library_file());
        // (what's found shows while the scan goes on, less often the longer it takes)
        let (mut shown, mut wait) = (std::time::Instant::now(), 1);
        let mut saved = move || {
            if shown.elapsed().as_secs() >= wait {
                (shown, wait) = (std::time::Instant::now(), (wait * 2).min(30));
                let _ = slint::invoke_from_event_loop(load);
            }
        };
        let mut found = 0;
        loop {
            let before = CHANGES.load(Ordering::Acquire);
            if let Ok(lib) = &lib {
                for a in &sources {
                    if SCAN.lock().is_ok_and(|s| s.1.is_some()) {
                        break;
                    }
                    let from = std::time::Instant::now();
                    match crate::library::scan::scan(lib, a, &mut saved) {
                        Ok(n) => {
                            found += n.read + n.forgotten;
                            if n.read + n.forgotten > 0 {
                                crate::note!(
                                    "scan of {}: {} there, {} read, {} gone, {:.1} s",
                                    crate::log::own(&a.name),
                                    n.seen,
                                    n.read,
                                    n.forgotten,
                                    from.elapsed().as_secs_f32()
                                );
                            }
                        }
                        Err(e) => crate::note!("scan of {}: {e}", crate::log::own(&a.name)),
                    }
                }
            }
            let mut scan = SCAN.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(next) = scan.1.take() {
                (sources, noticed) = (next, false);
            } else if CHANGES.load(Ordering::Acquire) == before || lib.is_err() {
                scan.0 = false;
                break;
            }
        }
        if noticed && found == 0 {
            return;
        }
        let _ = slint::invoke_from_event_loop(|| {
            // (a newer one may have started meanwhile: that one says when it's done)
            let running = SCAN.lock().is_ok_and(|s| s.0);
            // (choices for photos that weren't here till now)
            crate::results::due();
            with(|s, _| s.scanning = running);
            load_then(move |s, ui| {
                if !running {
                    say_needs(s);
                }
                // (everything was looked at, and it isn't there)
                if !running && let Some(p) = s.to_open.take() {
                    let name = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
                    ui.set_note(
                        tr!(
                            "“{}” isn't in the folders Photos shows. Add its folder in Options",
                            name
                        )
                        .into(),
                    );
                    ui.set_note_undo(false);
                }
                if ui.get_options() {
                    show_options(s, ui);
                }
            });
        });
    });
}

/// Nothing here for the file manager to show.
fn only_there(ui: &PhotosWindow, account: &str) {
    let text = tr!("This one is only on OneDrive, so there's no file of it here");
    ui.set_note_undo(false);
    ui.set_note(crate::storage::said_of(account, text).into());
}

/// Does DriveDeck keep folders of this account on this computer?
fn keeps(account: &str) -> bool {
    sources::added_folder(account).is_none() && !connect::is_ours(account)
}

/// An account that's shown under another name than before (it's in DriveDeck now too, or isn't any more) has
/// all that's yours, and what was left out of it.
fn same_ones(sources: &[Source]) {
    for a in sources {
        if let Some(n) = drivedeck_core::nextcloud::account(&a.id) {
            // (DriveDeck then leaves it when it signs out itself)
            n.used_by("photos", true);
        }
    }
    let renamed = crate::storage::onedrive::renamed(&crate::storage::accounts());
    if renamed.is_empty() {
        return;
    }
    let mut st = crate::settings::load();
    let before = st.clone();
    let lib = Library::open(&library_file());
    for (was, now) in renamed {
        if let Ok(l) = &lib
            && let Err(e) = l.account_is_now(&was, &now)
        {
            crate::note!("accounts: {e}");
            continue;
        }
        for (a, _) in st.left_out.iter_mut().filter(|l| l.0 == was) {
            a.clone_from(&now);
        }
        crate::storage::onedrive::note_drive(&was, None);
        // (the sign-in of the one that isn't shown is still good, and still known)
        if crate::storage::onedrive::is_own(&was) {
            crate::storage::onedrive::note_drive(
                &was,
                crate::storage::onedrive::drive_of(&now).as_deref(),
            );
        }
    }
    if st != before {
        crate::settings::save(&st);
    }
}

/// Shows these accounts and folders from now on, and brings the library up to date with them.
fn use_sources(sources: Vec<Source>) {
    same_ones(&sources);
    with(|s, ui| {
        let of = |s: &Source| s.id.clone();
        s.names = sources.iter().map(|a| (of(a), a.name.clone())).collect();
        s.roots = sources.iter().map(|a| (of(a), a.root.clone())).collect();
        s.skip = sources.iter().map(|a| (of(a), a.skip.clone())).collect();
        *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = shown_now(s);
        let accounts = crate::storage::accounts();
        s.synced = sources
            .iter()
            .filter(|a| {
                sources::added_folder(&a.id).is_none()
                    || sources::synced_by(&a.root, &accounts).is_some()
            })
            .map(of)
            .collect();
        s.scanning = !sources.is_empty();
        let on = |own: bool| {
            sources.iter().any(|a| {
                sources::added_folder(&a.id).is_none()
                    && drivedeck_core::nextcloud::is_id(&a.id) == own
            })
        };
        ui.global::<U>().set_which(match (on(true), on(false)) {
            (true, false) => 1,
            (true, true) => 2,
            _ => 0,
        });
        ui.set_keeps(sources.iter().any(|a| keeps(&a.id)));
    });
    load();
    crate::online::watch(&library_file(), &sources, || {
        // (what another computer chose for the photos that just came is taken in)
        crate::results::due();
        let twice = crate::online::may_be_twice();
        let _ = slint::invoke_from_event_loop(move || {
            if twice {
                let now = sources::current();
                let same = with(|s, _| {
                    now.iter().all(|a| s.roots.contains_key(&a.id)) && now.len() == s.roots.len()
                });
                if same == Some(false) {
                    return use_sources(now);
                }
            }
            load();
        });
    });
    let all = sources.clone();
    crate::watch::start(&sources, move || {
        // (after the one that's running, which would end early for this one)
        if SCAN.lock().is_ok_and(|s| s.0) {
            return false;
        }
        scan_in_background(all.clone(), true);
        true
    });
    // (also when nothing is left: a running scan then stops looking at what was turned off)
    scan_in_background(sources, false);
}

/// What the lists in Options stand for: accounts, added folders, folders left out.
type OptionRows = (Vec<String>, Vec<String>, Vec<(String, String)>);
thread_local! {
    static OPTIONS: RefCell<OptionRows> = const { RefCell::new((Vec::new(), Vec::new(), Vec::new())) };
}

/// Changes what Photos looks at. `how` can say why it didn't work.
fn change_sources(how: impl FnOnce(&mut crate::settings::Settings, &[Source]) -> Option<String>) {
    let accounts = crate::storage::accounts();
    let mut st = crate::settings::load();
    let before = st.clone();
    let problem = how(&mut st, &accounts);
    if st != before {
        crate::settings::save(&st);
        crate::results::due();
        use_sources(sources::chosen(&st, &accounts));
    }
    with(|s, ui| {
        ui.set_o_note(problem.unwrap_or_default().into());
        show_options(s, ui);
    });
}

/// Asks for a folder, then changes the settings with it.
fn pick(
    title: String,
    how: fn(&mut crate::settings::Settings, &[Source], &std::path::Path) -> Result<(), String>,
) {
    // (a double click asks once)
    static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if OPEN.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        let picked = crate::desktop::pick_folder(&title);
        OPEN.store(false, Ordering::Release);
        let _ = slint::invoke_from_event_loop(move || match picked {
            Ok(Some(dir)) => change_sources(|st, accounts| how(st, accounts, &dir).err()),
            Ok(None) => {}
            Err(e) => {
                crate::note!("Folder picker: {e}");
                with(|_, ui| ui.set_o_note(tr!("The folder picker couldn't be opened.").into()));
            }
        });
    });
}

/// "/home/me/Pictures" -> "~/Pictures".
fn short_path(p: &std::path::Path) -> String {
    // (nobody on Windows knows "~")
    if cfg!(windows) {
        return p.display().to_string();
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.as_ref().and_then(|h| p.strip_prefix(h).ok()) {
        Some(rest) if !rest.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

/// OneDrive's own program keeps a folder here that Photos doesn't show yet.
fn onedrive_waits(st: &crate::settings::Settings, accounts: &[Source]) -> bool {
    crate::storage::onedrive::synced_folders()
        .iter()
        .any(|f| !sources::shows(st, accounts, &f.root))
}

/// Fills in the lists in Options.
fn show_options(s: &State, ui: &PhotosWindow) {
    use crate::storage::icloud;
    ui.global::<P>().set_on(s.people_on);
    let st = crate::settings::load();
    let accounts = crate::storage::accounts();
    ui.set_onedrive_there(onedrive_waits(&st, &accounts));
    let count = |s: &State, id: &str| {
        let (mut p, mut v) = (0, 0);
        let all = s.all.iter().flat_map(|i| everywhere(s, i));
        for i in all.filter(|i| i.account == id) {
            if i.video { v += 1 } else { p += 1 }
        }
        words::counted(p, v).to_lowercase()
    };
    let counts: HashMap<String, String> = s
        .roots
        .keys()
        .map(|id| (id.clone(), count(s, id)))
        .collect();
    let detail = |root: &std::path::Path, id: &str| {
        let what = match counts.get(id).map(String::as_str) {
            Some("") => tr!("no photos yet"),
            Some(c) => c.to_string(),
            None => String::new(),
        };
        let at = if crate::online::refused(id) {
            tr!("It has to be signed in to again")
        } else if crate::storage::only_online(root) {
            let server = drivedeck_core::nextcloud::account(id).map(|a| a.host().to_string());
            server.unwrap_or_else(|| tr!("Only on OneDrive"))
        } else {
            short_path(root)
        };
        [at, what]
            .into_iter()
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ")
    };
    let mut ids: OptionRows = Default::default();
    let mut rows: [Vec<OptionRow>; 3] = Default::default();
    for a in accounts.iter().filter(|a| !a.hidden) {
        ids.0.push(a.id.clone());
        rows[0].push(OptionRow {
            name: a.name.as_str().into(),
            detail: detail(&a.root, &a.id).into(),
            on: !st.accounts_off.contains(&a.id),
            more: match connect::is_ours(&a.id) {
                true if crate::online::refused(&a.id) => tr!("Sign in…").into(),
                true => tr!("Disconnect…").into(),
                false => Default::default(),
            },
        });
    }
    if let Some(k) = icloud::known() {
        ids.0.push(icloud::ID.into());
        rows[0].push(OptionRow {
            name: "iCloud".into(),
            detail: format!("{}  ·  {}", icloud::state(&k), short_path(&k.folder)).into(),
            on: !k.paused,
            more: if k.asks {
                tr!("Sign in…").into()
            } else if k.can_be_tried() {
                tr!("Try again").into()
            } else {
                tr!("Disconnect…").into()
            },
        });
    }
    for f in &st.folders {
        let a = Source::added(f);
        rows[1].push(OptionRow {
            name: a.name.as_str().into(),
            // (inside something else that's shown: counted there)
            detail: detail(&a.root, &a.id).into(),
            on: true,
            ..OptionRow::default()
        });
        ids.1.push(a.id);
    }
    for (id, f) in &st.left_out {
        let within = accounts
            .iter()
            .find(|a| a.id == *id)
            .map(|a| a.name.clone())
            .or_else(|| sources::added_folder(id).map(|f| Source::added(f).name))
            .unwrap_or_else(|| tr!("An account that's gone"));
        let (name, detail) = match f.strip_suffix('*') {
            Some("") => (within.clone(), tr!("only the photos not in a subfolder")),
            Some(f) => (
                f.trim_end_matches('/').to_string(),
                tr!("only the photos not in a subfolder, in {}", within),
            ),
            None => (f.trim_end_matches('/').to_string(), tr!("in {}", within)),
        };
        rows[2].push(OptionRow {
            name: name.into(),
            detail: detail.into(),
            ..OptionRow::default()
        });
        ids.2.push((id.clone(), f.clone()));
    }
    OPTIONS.with(|o| *o.borrow_mut() = ids);
    let [a, f, l] = rows.map(|r| ModelRc::new(VecModel::from(r)));
    ui.set_o_accounts(a);
    ui.set_o_folders(f);
    ui.set_o_left_out(l);
}

/// The most that's deleted at once: OneDrive's client takes a thousand for an accident, and stops
/// syncing.
const MOST: usize = 900;

/// The photos meant by a menu or a key: -1 the picked ones, in the timeline's order; a picked
/// photo stands for all of them.
fn about(s: &State, ui: &PhotosWindow, id: i64) -> Vec<i64> {
    if id < 0 || (s.selected.contains(&id) && !ui.get_viewing()) {
        s.items
            .iter()
            .map(|i| i.id)
            .filter(|i| s.selected.contains(i))
            .collect()
    } else {
        vec![id]
    }
}

/// The places to choose from: for nothing typed, where the photos just before and after were
/// taken; else the towns called so. Looked up off the window's thread.
fn offer_places(s: &mut State, ui: &PhotosWindow, typed: &str) {
    static ASKED: AtomicU64 = AtomicU64::new(0);
    let ask = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
    let typed = typed.trim().to_string();
    let first = those(&s.all, &s.asked_for).iter().map(|i| i.when).min();
    // (the picked ones may have places themselves: those of others are offered)
    let picked: HashSet<i64> = s.asked_for.iter().copied().collect();
    let around: Vec<(i64, i64)> = first.map_or(Vec::new(), |t| {
        let mut v: Vec<_> = s
            .all
            .iter()
            .filter(|i| (i.when - t).abs() <= 12 * 3600 && !picked.contains(&i.id))
            .map(|i| (i.id, i.when - t))
            .collect();
        v.sort_by_key(|x| x.1.abs());
        v
    });
    ui.set_ask_error("".into());
    // (Enter takes the first one: never one that was there before this was typed)
    s.offered.clear();
    ui.set_ask_folders(ModelRc::default());
    std::thread::spawn(move || {
        let found = if typed.is_empty() {
            places_around(&around)
        } else if let Some((lat, lon)) = crate::places::typed_point(&typed) {
            let near = crate::places::Places::towns()
                .and_then(|mut p| p.name(lat, lon))
                .map(|p| format!(", {}", p.town))
                .unwrap_or_default();
            vec![crate::places::Town {
                name: format!("{lat}, {lon}{near}"),
                lat,
                lon,
            }]
        } else {
            // (typing goes on: only the last one is looked for)
            std::thread::sleep(std::time::Duration::from_millis(120));
            if ASKED.load(Ordering::Acquire) != ask {
                return;
            }
            crate::places::find(&typed, 8)
        };
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                if ASKED.load(Ordering::Acquire) != ask || ui.get_ask() != 11 {
                    return;
                }
                if found.is_empty() && !typed.is_empty() {
                    ui.set_ask_error(tr!("No town called that. Try a bigger one close by.").into());
                }
                let names: Vec<slint::SharedString> =
                    found.iter().map(|t| t.name.as_str().into()).collect();
                s.offered = found;
                ui.set_ask_folders(ModelRc::new(VecModel::from(names)));
            });
        });
    });
}

/// Where the photos nearest in time were taken, each place once: "Same as 12 minutes later: Seattle".
fn places_around(near: &[(i64, i64)]) -> Vec<crate::places::Town> {
    let Ok(lib) = Library::open(&library_file()) else {
        return Vec::new();
    };
    let (at, names) = (
        lib.coordinates().unwrap_or_default(),
        lib.spots().unwrap_or_default(),
    );
    let mut out: Vec<crate::places::Town> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (id, off) in near {
        let Some(&(lat, lon)) = at.get(id) else {
            continue;
        };
        let Some(n) = names.get(&crate::places::spot(lat, lon)) else {
            continue;
        };
        if n.town.is_empty() || !seen.insert(n.town.clone()) {
            continue;
        }
        out.push(crate::places::Town {
            name: format!("{}: {}", apart(*off), n.town),
            lat,
            lon,
        });
        if out.len() == 4 {
            break;
        }
    }
    out
}

/// "Same as a photo 12 minutes later". `off`: seconds.
fn apart(off: i64) -> String {
    let minutes = (off.abs() + 30) / 60;
    let long = match minutes {
        0 => return tr!("Same as a photo taken that minute"),
        m @ 1..=89 => tr!("{n} minute" | "{n} minutes" % m),
        m => tr!("{n} hour" | "{n} hours" % (m + 30) / 60),
    };
    if off < 0 {
        tr!("Same as a photo taken {} before", long)
    } else {
        tr!("Same as a photo taken {} later", long)
    }
}

/// Notes where photos were taken (None: not known after all), and shows it. While others are being
/// saved it waits for its turn.
fn tell_place(s: &mut State, ui: &PhotosWindow, ids: Vec<i64>, at: Option<(f64, f64)>) {
    tell_each(s, ui, ids.into_iter().map(|i| (i, at)).collect(), false);
}

/// The same, each its own, and only for those that still have none.
fn fill_places(s: &mut State, ui: &PhotosWindow, at: Vec<(i64, (f64, f64))>) {
    let each = at.into_iter().map(|(i, at)| (i, Some(at))).collect();
    tell_each(s, ui, each, true);
}

fn tell_each(
    s: &mut State,
    ui: &PhotosWindow,
    each: Vec<(i64, Option<(f64, f64)>)>,
    missing_only: bool,
) {
    let at = each.first().and_then(|e| e.1);
    let ids: Vec<i64> = each.iter().map(|e| e.0).collect();
    let waits = ui.get_busy();
    ui.set_busy(true);
    PLACING.fetch_add(1, Ordering::AcqRel);
    let shown = s.viewing.and_then(|i| s.items.get(i)).map(|i| i.id);
    let roots = s.roots.clone();
    // (now, not when it's done: others may be picked by then)
    for id in &ids {
        s.selected.remove(id);
    }
    show(s, ui);
    if waits || ids.len() > 20 {
        ui.set_note(tr!("Saving the location…").into());
        ui.set_note_undo(false);
    }
    // (before and after: a scan that ends in between must look again too)
    CHANGES.fetch_add(1, Ordering::AcqRel);
    let (working, turn) = (Working::new(), Turn::take());
    std::thread::spawn(move || {
        let _working = working;
        turn.wait();
        let save = |l: Library| -> rusqlite::Result<_> {
            // (where they are now: what went before may have moved them)
            let mut of = Vec::new();
            let mut missing = 0;
            for (id, at) in &each {
                if let Some((account, path)) = l.place_of(*id)?
                    && let Some(root) = roots.get(&account).cloned()
                {
                    let t = Target {
                        account,
                        root,
                        path,
                    };
                    of.push((t, *at));
                } else {
                    missing += 1;
                }
            }
            // (some have a place and some don't: it's for those that don't. All have one: it's wrong)
            let has = |t: &Target| {
                let id = l.id_of(&t.account, &t.path).ok().flatten()?;
                let has = l.details(id).ok().flatten()?.latitude.is_some();
                Some((has, l.told_place(id).ok().flatten().is_some()))
            };
            let known: Vec<_> = of.iter().map(|o| has(&o.0).unwrap_or_default()).collect();
            let wrong = known.iter().all(|k| k.0) && !missing_only;
            if at.is_some() && !wrong {
                let mut k = known.iter();
                of.retain(|_| k.next().is_some_and(|k| !k.0 || (k.1 && !missing_only)));
            }
            // (those that say so already)
            let near =
                |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5;
            let there = |(t, at): &changes::Placed| {
                let id = l.id_of(&t.account, &t.path).ok().flatten()?;
                let d = l.details(id).ok().flatten()?;
                Some(near((d.latitude?, d.longitude?), (*at)?))
            };
            let kept_own = known.len() - of.len();
            // (only Photos knows it, though the file could hold it: it's tried again)
            let unwritten = |t: &Target| {
                let id = l.id_of(&t.account, &t.path).ok().flatten()?;
                let told = l.told_place(id).ok().flatten().is_some();
                let can = crate::engine::place_in::can(std::path::Path::new(&t.path));
                Some(told && can && !l.place_in_file(id).ok()?)
            };
            of.retain(|o| !there(o).unwrap_or(false) || unwritten(&o.0).unwrap_or(false));
            let asked = of.len();
            let own = of.iter().any(|(t, _)| {
                let id = l.id_of(&t.account, &t.path).ok().flatten();
                id.is_some_and(|id| l.own_place(id).is_ok_and(|o| o.is_some()))
            });
            let told = changes::tell_places(&l, of, &before_places());
            CHANGES.fetch_add(1, Ordering::AcqRel);
            let (changed, beside, unsaved) = told?;
            let again = unsaved
                .these
                .iter()
                .filter(|u| changed.iter().any(|c| c.0 == u.0))
                .count();
            let beside = beside.saturating_sub(again);
            // (its names too, right away: search and the headings go by them)
            if let Some((lat, lon)) = at
                && let Some(mut p) = crate::places::Places::open()
            {
                let named = p.name(lat, lon).unwrap_or_default();
                // (the photos are changed already: its name can be looked up again)
                let _ = l.put_spot(crate::places::spot(lat, lon), p.version(), &named);
            }
            let failed = asked - changed.len() + missing;
            let left = (kept_own, failed, again);
            Ok((changed, beside, (towns(&l), placed(&l)), wrong, own, left))
        };
        let done = carefully(|| {
            Library::open(&library_file())
                .and_then(save)
                .map_err(|e| e.to_string())
        })
        .and_then(|d| d);
        drop(turn);
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                ui.set_busy(PLACING.fetch_sub(1, Ordering::AcqRel) > 1);
                ui.set_note_undo(false);
                let (changed, beside, towns, wrong, own, (left, failed, again)) = match done {
                    Ok(d) => d,
                    Err(e) => return ui.set_note(tr!("That didn't work: {}", e).into()),
                };
                let mut text = match (at, changed.len(), left) {
                    (None, 0, _) => tr!("The photo couldn't be changed, so its location stays"),
                    (_, 0, _) if failed == 0 && left == 0 => {
                        tr!("That's their location already")
                    }
                    (_, 0, _) => tr!(
                        "Nothing changed: the photo has a location of its own, or couldn't be changed"
                    ),
                    (None, ..) if own => tr!("The photo's own location is back"),
                    (None, ..) => tr!("Location taken away"),
                    (_, 1, 0) if wrong => tr!("Location changed"),
                    (_, n, 0) if wrong => tr!("Location changed for {}", words::photos(n)),
                    (_, 1, 0) => tr!("Location added"),
                    (_, n, 0) => tr!("Location added to {}", words::photos(n)),
                    (_, n, l) => {
                        tr!(
                            "Location added to {}. {} had one of their own",
                            words::photos(n),
                            l
                        )
                    }
                };
                if failed > 0 && !changed.is_empty() {
                    text.push_str(&tr!(". {} couldn't be saved: try those again", failed));
                }
                if again > 0 {
                    text.push_str(&tr!(
                        ". For {} only Photos knows it for now, as the file couldn't be changed: add it once more later",
                        words::photos(again)
                    ));
                }
                if beside > 0 {
                    text.push_str(&match (beside, changed.len()) {
                        (1, 1) => tr!(". Only Photos knows it: the file can't hold it"),
                        (b, n) if b == n => {
                            tr!(". Only Photos knows it: the files can't hold it")
                        }
                        (b, _) => tr!(". For {} of them only Photos knows it", b),
                    });
                }
                ui.set_note(text.into());
                if !changed.is_empty() {
                    s.done.push(Change::Places(changed, before_places()));
                    ui.set_note_undo(true);
                }
                known_changed();
                (s.towns, s.placed) = towns;
                memories_again(s, ui);
                forget_texts(s);
                if s.view == 5 {
                    map_page::look(s);
                }
                if !s.query.is_empty() {
                    apply_filter(s);
                }
                show(s, ui);
                if let (Some(i), Some(id)) = (s.viewing, shown)
                    && s.items.get(i).is_some_and(|x| x.id == id)
                    && ids.contains(&id)
                {
                    place_again(s, ui, id);
                }
                tidy::refresh(s, ui);
            });
        });
    });
}

/// The opened photo's place, after it changed.
fn place_again(s: &mut State, ui: &PhotosWindow, id: i64) {
    let lib = Library::open(&library_file()).ok();
    let d = lib
        .as_ref()
        .and_then(|l| l.details(id).ok().flatten())
        .unwrap_or_default();
    ui.set_v_told_in(
        lib.as_ref()
            .is_some_and(|l| l.place_in_file(id).unwrap_or(false)),
    );
    ui.set_v_own(
        lib.as_ref()
            .is_some_and(|l| l.own_place(id).is_ok_and(|o| o.is_some())),
    );
    ui.set_v_told(lib.and_then(|l| l.told_place(id).ok().flatten()).is_some());
    ui.set_v_has_map(false);
    ui.set_v_map(Image::default());
    ui.set_v_towns(ModelRc::default());
    s.place = d.latitude.zip(d.longitude);
    draw_own_map(s);
    draw_map(s);
    show_place(s, ui);
}

/// Asks before links are made for a photo, or the picked ones (-1).
fn ask_share(s: &mut State, ui: &PhotosWindow, id: i64) {
    let ids: HashSet<i64> = about(s, ui, id).into_iter().collect();
    let these: Vec<&Item> = s.all.iter().filter(|i| ids.contains(&i.id)).collect();
    let files: Vec<PathBuf> = these
        .iter()
        .filter_map(|i| Some(s.roots.get(&i.account)?.join(&i.path)))
        .collect();
    // (which of them hold a place: only looked up for as many as can be shared)
    let few = these.len() <= crate::share::MOST;
    let places = Library::open(&library_file())
        .ok()
        .filter(|_| few)
        .map_or(0, |l| {
            let has = |i: &&&Item| {
                let place = l.details(i.id).ok().flatten();
                // (one you told only counts when it's in the file too)
                place.is_some_and(|d| d.latitude.is_some())
                    && (l.told_place(i.id).ok().flatten().is_none()
                        || l.place_in_file(i.id).unwrap_or(false)
                        || l.own_place(i.id).is_ok_and(|o| o.is_some()))
            };
            these.iter().filter(has).count()
        });
    let videos = these.iter().filter(|i| i.video).count();
    let what = match (these.len(), videos) {
        (0, _) => return,
        (1, 0) => tr!("this photo"),
        (1, _) => tr!("this video"),
        (n, 0) => tr!("these {}", words::photos(n)),
        (n, v) if n == v => tr!("these {}", words::videos(n)),
        (n, _) => tr!("these {} photos and videos", words::grouped(n)),
    };
    ready_to_share(s, ui, &files, &what, false, places);
}

fn ready_to_share(
    s: &mut State,
    ui: &PhotosWindow,
    files: &[PathBuf],
    what: &str,
    folder: bool,
    places: usize,
) {
    use crate::share;
    ui.set_note_undo(false);
    if files.len() > share::MOST {
        let text = tr!(
            "That would be {} links. Pick {} or fewer, or share their folder.",
            words::grouped(files.len()),
            share::MOST
        );
        return ui.set_note(text.into());
    }
    match share::spots(files, &crate::storage::accounts()) {
        Err(why) => ui.set_note(why.into()),
        Ok(spots) => {
            ui.set_ask_title(tr!("Share {}?", what).into());
            ui.set_ask_text(share::before(&spots, what, folder, places).into());
            ui.set_ask_error("".into());
            ui.set_ask_name("".into());
            s.links.clear();
            s.share = spots;
            ui.set_ask(9);
        }
    }
}

/// The links are there, or not.
fn shared(
    s: &mut State,
    ui: &PhotosWindow,
    of: &[crate::share::Spot],
    made: Vec<(String, drivedeck_core::graph::LinkScope)>,
    problem: Option<String>,
) {
    ui.set_busy(false);
    if made.is_empty() {
        let why = problem.unwrap_or_else(|| tr!("It didn't answer."));
        // (it was closed meanwhile)
        if ui.get_ask() != 9 || s.share != of {
            ui.set_note_undo(false);
            return ui.set_note(tr!("No link was made. {}", why).into());
        }
        return ui.set_ask_error(why.into());
    }
    // (also when it was closed meanwhile: the link works, so it's shown. Another question that's
    // open by now stays)
    if ui.get_ask() != 0 && (ui.get_ask() != 9 || s.share != of) {
        ui.set_note_undo(false);
        return ui.set_note(tr!("The link was made. Share it again to see it").into());
    }
    ui.set_ask_title(match made.len() {
        1 => tr!("Your link is ready").into(),
        n => tr!("Your {n} link is ready" | "Your {n} links are ready" % n).into(),
    });
    ui.set_ask_text(crate::share::after(of, &made).into());
    ui.set_ask_error(problem.unwrap_or_default().into());
    s.links = made.into_iter().map(|m| m.0).collect();
    ui.set_ask_links(s.links.join("\n").into());
    ui.set_ask(10);
}

/// Copies one photo as a picture, every pixel of it; or, for several, videos, or when asked, the
/// files themselves.
fn copy(s: &mut State, ui: &PhotosWindow, id: i32, files: bool) {
    let ids = about(s, ui, i64::from(id));
    let found: Vec<(PathBuf, bool)> = match &s.loose {
        Some(l) => vec![(l.file.clone(), l.item.video)],
        None => those(&s.all, &ids)
            .into_iter()
            .filter_map(|i| Some((s.roots.get(&i.account)?.join(&i.path), i.video)))
            .collect(),
    };
    ui.set_note_undo(false);
    let Some((first, video)) = found.first().cloned() else {
        return;
    };
    let Some(clipboard) = &mut s.clipboard else {
        ui.set_note(tr!("Copying doesn't work on this desktop yet").into());
        return;
    };
    if files || video || found.len() > 1 {
        let n = found.len();
        let far: Vec<&Item> = those(&s.all, &ids)
            .into_iter()
            .filter(|i| i.online)
            .collect();
        if !far.is_empty() {
            let text = tr!("These are only on OneDrive. Use “Save a copy” to get them");
            let accounts = far.iter().map(|i| i.account.as_str());
            ui.set_note(crate::storage::said_of_all(accounts, text).into());
            return;
        }
        clipboard.copy(Content::Files(found.into_iter().map(|f| f.0).collect()));
        ui.set_note(match n {
            1 => tr!("File copied. Paste it in a folder").into(),
            n => tr!("{n} file copied. Paste it in a folder"
                | "{n} files copied. Paste them in a folder" % n)
            .into(),
        });
        return;
    }
    // (copied right away, while the click counts; made ready meanwhile, and a paste waits for it)
    let picture = Arc::new(Later::default());
    clipboard.copy(Content::Picture(picture.clone()));
    ui.set_note(tr!("Copying…").into());
    std::thread::spawn(move || {
        let made = crate::online::here(&first)
            .ok()
            .and_then(|f| thumbs::full_png(&f));
        let (png, size) = made.map(|(png, w, h)| (png, (w, h))).unzip();
        picture.set(png);
        let note = match size {
            Some((w, h)) => match picture.went() {
                Went::Copied => tr!("Copied at full size, {} × {}", w, h),
                Went::Replaced => {
                    tr!(
                        "The clipboard changed meanwhile, so this photo wasn't copied. Copy it again"
                    )
                }
                Went::Newer => return,
                Went::Failed => tr!("This photo couldn't be copied. Try it again"),
            },
            None => tr!("This photo can't be read, so it wasn't copied"),
        };
        let _ = slint::invoke_from_event_loop(move || {
            with(|_, ui| {
                if ui.get_note() == tr!("Copying…").as_str() {
                    ui.set_note(note.into());
                }
            });
        });
    });
}

/// Asks before deleting (1), or for a new name (2) or folder (3). `id` -1: the picked photos; a
/// picked photo stands for all of them.
fn ask(s: &mut State, ui: &PhotosWindow, id: i32, what: i32) {
    let id = i64::from(id);
    s.copies.asking = false;
    s.asked_for = about(s, ui, id);
    if !ui.get_viewing() && what != 2 {
        let these = std::mem::take(&mut s.asked_for);
        s.asked_for = stacked::whole(s, these);
    }
    let about = those(&s.all, &s.asked_for);
    let Some(one) = about.first() else { return };
    let videos = about.iter().filter(|i| i.video).count();
    let what_kind = match (about.len(), videos) {
        (1, 0) => tr!("this photo"),
        (1, _) => tr!("this video"),
        (n, 0) => words::photos(n),
        (n, v) if n == v => words::videos(n),
        (n, _) => tr!("{} photos and videos", words::grouped(n)),
    };
    ui.set_ask_error("".into());
    ui.set_ask_text("".into());
    ui.set_ask_name("".into());
    if what == 4 {
        ui.set_ask_title(tr!("Add {} to an album", what_kind).into());
        offer_albums(s, ui, "");
        ui.set_ask(4);
        return;
    }
    if what == 13 {
        ui.set_ask_title(tr!("Tag {}", what_kind).into());
        marks::offer(s, ui, "");
        ui.set_ask(13);
        return;
    }
    let refuse = |ui: &PhotosWindow, why: &str| {
        ui.set_note(why.into());
        ui.set_note_undo(false);
    };
    match what {
        1 => {
            let videos = about.iter().filter(|i| s.live.contains_key(&i.id)).count();
            if about.len() <= MOST && about.len() + videos > MOST {
                return refuse(
                    ui,
                    &tr!(
                        "That's a lot at once. Pick fewer than 900 to delete: a Live Photo counts as two."
                    ),
                );
            }
            if about.len() > MOST {
                return refuse(
                    ui,
                    &tr!("That's a lot at once. Pick fewer than 900 to delete."),
                );
            }
            ui.set_ask_title(tr!("Delete {}?", what_kind).into());
            ui.set_ask_text(where_deleted_go(s, &about).into());
        }
        2 => {
            let name = one.path.rsplit('/').next().unwrap_or(&one.path);
            ui.set_ask_title(tr!("Rename {}", what_kind).into());
            ui.set_ask_name(name.rsplit_once('.').map_or(name, |(n, _)| n).into());
            if about.len() > 1 {
                let text = tr!(
                    "Each gets this name and a number, by date, the oldest first: “Beach 1”, “Beach 2”, and so on."
                );
                ui.set_ask_text(text.into());
                ui.set_ask_name(name_in(folder_of(&one.path).trim_end_matches('/')).into());
            }
        }
        _ => {
            if about.iter().any(|i| i.account != one.account) {
                return refuse(
                    ui,
                    &tr!(
                        "Those are in different accounts. Move each account's photos by themselves."
                    ),
                );
            }
            ui.set_ask_title(tr!("Move {} to…", what_kind).into());
            offer_folders(s, ui, "");
        }
    }
    ui.set_ask(what);
}

/// What deleting does, wherever these are.
fn where_deleted_go(s: &State, items: &[&Item]) -> String {
    let all: Vec<&Item> = items.iter().flat_map(|i| everywhere(s, i)).collect();
    let text = where_they_go(&all, &s.roots);
    if all.len() == items.len() {
        return text;
    }
    let two = items.iter().filter(|i| s.doubles.contains_key(&i.id));
    let names: std::collections::BTreeSet<&str> = two
        .flat_map(|i| everywhere(s, i))
        .filter_map(|i| s.names.get(&i.account).map(String::as_str))
        .collect();
    let names: Vec<&str> = names.into_iter().collect();
    let both = tr!(
        "What's in more than one account is deleted from all of them: {}.",
        names.join(", ")
    );
    format!("{both} {text}")
}

/// What deleting does, as the accounts' sync is set up.
fn where_they_go(items: &[&Item], roots: &HashMap<String, PathBuf>) -> String {
    let (online, here): (Vec<&Item>, Vec<&Item>) = items.iter().partition(|i| i.online);
    if !online.is_empty() {
        let back = online
            .iter()
            .all(|i| crate::online::can_restore(&i.account));
        let accounts = || online.iter().map(|i| i.account.as_str());
        let mut text = if accounts().any(crate::online::nextcloud::keeps_no_deleted) {
            tr!(
                "What's only on a server without a recycle bin is kept on this computer for 30 days after you delete it there. You can undo this."
            )
        } else if back {
            tr!(
                "What's only on OneDrive goes to OneDrive's recycle bin, which keeps it for about a month. You can undo this."
            )
        } else {
            tr!(
                "What's only on OneDrive goes to OneDrive's recycle bin. To get it back, open the recycle bin on the OneDrive website."
            )
        };
        text = crate::storage::said_of_all(accounts(), text);
        if !here.is_empty() {
            text = format!("{text} {}", where_they_go(&here, roots));
        }
        return text;
    }
    let all = crate::storage::accounts();
    // (a folder added by hand may still be in an account's synced folder)
    // (or only a part of it is: so each photo's own folder is asked about, once)
    let synced: HashSet<String> = items
        .iter()
        .map(|i| {
            let dir = i.path.rsplit_once('/').map_or("", |(d, _)| d);
            (i.account.as_str(), dir)
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .filter_map(|(id, dir)| match sources::added_folder(id) {
            Some(_) => sources::synced_by(&roots.get(id)?.join(dir), &all),
            None => Some(id.to_string()),
        })
        .collect();
    if synced.is_empty() {
        return tr!("This PC keeps deleted files in its trash. You can undo this.");
    }
    let on = |a: &str, key: &str| {
        drivedeck_core::core::ClientConfig::load(std::path::Path::new(a))
            .get(key)
            .is_some_and(|v| v == "true")
    };
    // (accounts that only download, or keep what's deleted here)
    let text = if synced
        .iter()
        .any(|a| on(a, "download_only") || (on(a, "upload_only") && on(a, "no_remote_delete")))
    {
        tr!(
            "They go to this PC's trash. This account's sync settings don't send deletions to OneDrive, so they stay there. You can undo this."
        )
    } else {
        tr!(
            "This deletes from every device: OneDrive keeps deleted files in its recycle bin for about a month, and this PC keeps them in its trash. You can undo this."
        )
    };
    crate::storage::said_of_all(synced.iter().map(String::as_str), text)
}

/// The account's folders with what's typed in their name, and that as a new one if it isn't there.
fn offer_folders(s: &State, ui: &PhotosWindow, typed: &str) {
    let Some(acc) = s
        .asked_for
        .first()
        .and_then(|id| s.all.iter().find(|i| i.id == *id))
        .map(|i| i.account.as_str())
    else {
        return;
    };
    let folders = folders_of(
        s.all
            .iter()
            .filter(|i| i.account == acc)
            .map(|i| i.path.as_str()),
    );
    let typed = typed.trim().trim_matches('/');
    let low = typed.to_lowercase();
    let there = folders.iter().any(|f| f.to_lowercase() == low);
    let mut found: Vec<slint::SharedString> = folders
        .iter()
        .filter(|f| f.to_lowercase().contains(&low))
        .map(Into::into)
        .collect();
    very_one_first(&mut found, typed);
    found.truncate(200);
    let bad = typed
        .split('/')
        .find_map(crate::storage::files::bad_name)
        .filter(|_| !typed.is_empty());
    ui.set_ask_error(
        if there {
            String::new()
        } else {
            bad.clone().unwrap_or_default()
        }
        .into(),
    );
    let new = if there || bad.is_some() { "" } else { typed };
    ui.set_ask_new(new.into());
    ui.set_ask_folders(ModelRc::new(VecModel::from(found)));
}

/// The one that's called just what was typed is on top: that's the one Enter takes.
fn very_one_first(names: &mut [slint::SharedString], typed: &str) {
    let low = typed.trim().to_lowercase();
    names.sort_by_key(|n| (*n != typed.trim(), n.to_lowercase() != low));
}

/// Every folder in some paths, the ones above them and the top one (""), in order.
fn folders_of<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut all = std::collections::BTreeSet::from([""]);
    for p in paths {
        let mut p = p;
        while let Some((up, _)) = p.rsplit_once('/') {
            if !all.insert(up) {
                break;
            }
            p = up;
        }
    }
    let mut all: Vec<String> = all.into_iter().map(str::to_string).collect();
    all.sort_by_key(|f| f.to_lowercase());
    all
}

/// The photos with these numbers, in that order. (Looking through all of them for each one would
/// take minutes once everything is picked.)
fn those<'a>(all: &'a [Item], ids: &[i64]) -> Vec<&'a Item> {
    if ids.len() < 4 {
        return ids
            .iter()
            .filter_map(|id| all.iter().find(|i| i.id == *id))
            .collect();
    }
    let at: HashMap<i64, &Item> = all.iter().map(|i| (i.id, i)).collect();
    ids.iter().filter_map(|id| at.get(id).copied()).collect()
}

/// The videos of the Live Photos a question is about: what happens to the photo happens to them.
struct Live(HashMap<(String, String), Target>);

fn live_of(s: &State) -> Live {
    let mut out = HashMap::new();
    for i in those(&s.all, &s.asked_for) {
        if let (Some(v), Some(root)) = (s.live.get(&i.id), s.roots.get(&i.account)) {
            let video = Target {
                account: v.account.clone(),
                root: root.clone(),
                path: v.path.clone(),
            };
            out.insert((i.account.clone(), i.path.clone()), video);
        }
    }
    Live(out)
}

impl Live {
    fn of(&self, photo: &Target) -> Option<Target> {
        let key = (photo.account.clone(), photo.path.clone());
        self.0.get(&key).cloned()
    }

    fn add(&self, photos: &mut Vec<Target>) {
        let more: Vec<Target> = photos.iter().filter_map(|t| self.of(t)).collect();
        photos.extend(more);
    }
}

/// The same photos (and videos of Live Photos) in other accounts: they're deleted together, or the other
/// one would show up instead.
struct Twins(HashMap<(String, String), Vec<Target>>);

fn twins_of(s: &State) -> Twins {
    let mut out = HashMap::new();
    if s.doubles.is_empty() {
        return Twins(out);
    }
    let about = those(&s.all, &s.asked_for);
    let videos = about.iter().filter_map(|i| s.live.get(&i.id));
    for i in about.iter().copied().chain(videos) {
        let more: Vec<Target> = (everywhere(s, i).skip(1))
            .filter_map(|c| {
                Some(Target {
                    account: c.account.clone(),
                    root: s.roots.get(&c.account)?.clone(),
                    path: c.path.clone(),
                })
            })
            .collect();
        if !more.is_empty() {
            out.insert((i.account.clone(), i.path.clone()), more);
        }
    }
    Twins(out)
}

impl Twins {
    /// Each with the one it's the same as.
    fn of(&self, targets: &[Target]) -> Vec<(Target, Target)> {
        let mut out = Vec::new();
        for t in targets {
            let key = (t.account.clone(), t.path.clone());
            let all = self.0.get(&key).into_iter().flatten();
            out.extend(all.map(|c| (t.clone(), c.clone())));
        }
        out
    }
}

/// Two changes that are taken back together.
fn both(a: changes::Outcome, b: changes::Outcome) -> changes::Outcome {
    match (a, b) {
        ((Change::Moved(mut x), p), (Change::Moved(y), q)) => {
            x.extend(y);
            (Change::Moved(x), p.or(q))
        }
        ((Change::MovedOnline(mut x, mut f), p), (Change::MovedOnline(y, g), q)) => {
            x.extend(y);
            f.extend(g);
            (Change::MovedOnline(x, f), p.or(q))
        }
        ((Change::MovedOnline(mut x, f), p), (Change::Moved(y), q))
        | ((Change::Moved(mut x), p), (Change::MovedOnline(y, f), q)) => {
            x.extend(y);
            (Change::MovedOnline(x, f), p.or(q))
        }
        (a, _) => a,
    }
}

/// A photo's moving part came to its end.
pub(crate) fn moved_through() {
    // (a moment later: whoever says so may have the state in use)
    let _ = slint::invoke_from_event_loop(slideshow::video_ended);
}

/// Plays a video over the picture from where it is, here or online, if it's still `wanted` by then.
fn motion_from(file: PathBuf, unasked: bool, wanted: impl Fn(&State) -> bool + Send + 'static) {
    std::thread::spawn(move || {
        // (nobody asked for it, so it isn't fetched)
        if unasked && files::is_online_only(&file) {
            return;
        }
        let from = if file.exists() {
            Ok(file)
        } else {
            match crate::online::far(&file) {
                Some(f) => crate::online::stream(&f).map_err(|e| e.words),
                None => Ok(file),
            }
        };
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                if !wanted(s) || (unasked && ui.get_editing()) {
                    return;
                }
                match from {
                    Ok(f) => crate::player::open_motion(ui, f, None, unasked),
                    Err(_) if unasked => {}
                    Err(why) => {
                        ui.set_note(why.into());
                        ui.set_note_undo(false);
                        // (the slideshow goes on)
                        moved_through();
                    }
                }
            });
        });
    });
}

/// A photo that moves does so once when it's opened, if it's still looked at a moment later (not
/// for each one that's leafed past), and not where the desktop asks for less movement.
fn moves_by_itself(ui: &PhotosWindow, opened: u64) {
    if ui.global::<T>().get_calm() {
        return;
    }
    slint::Timer::single_shot(std::time::Duration::from_millis(500), move || {
        with(|s, ui| {
            if s.view_gen == opened
                && ui.get_viewing()
                && ui.get_v_moves()
                && !ui.global::<V>().get_motion()
                && !ui.get_editing()
                && !ui.global::<S>().get_on()
            {
                play_motion(s, ui, true);
            }
        });
    });
}

/// Plays the opened photo's few seconds of video; pressed again, stops. `unasked`: by itself.
fn play_motion(s: &State, ui: &PhotosWindow, unasked: bool) {
    if ui.global::<V>().get_motion() {
        return crate::player::close(ui);
    }
    let Some((it, file)) = viewed(s) else {
        return;
    };
    let (live, opened) = (s.live.get(&it.id), s.view_gen);
    if let (Some(v), Some(root)) = (live, s.roots.get(&it.account)) {
        return motion_from(root.join(&v.path), unasked, move |s| s.view_gen == opened);
    }
    std::thread::spawn(move || {
        let video = crate::online::here(&file)
            .ok()
            .and_then(|f| crate::engine::motion::video(&f));
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                if s.view_gen != opened || (unasked && ui.get_editing()) {
                    return;
                }
                match video {
                    Some(v) => {
                        crate::player::open_motion(ui, v.path(), Some(v), unasked);
                    }
                    None if unasked => {}
                    None => {
                        ui.set_note(
                            tr!("The moving part of this photo isn't there any more").into(),
                        );
                        ui.set_note_undo(false);
                    }
                }
            });
        });
    });
}

/// What a question is about, here or only online.
fn targets(s: &State) -> Vec<Target> {
    those(&s.all, &s.asked_for)
        .into_iter()
        .filter_map(|i| {
            Some(Target {
                account: i.account.clone(),
                root: s.roots.get(&i.account)?.clone(),
                path: i.path.clone(),
            })
        })
        .collect()
}

/// Where photos are kept for a month as they were before a place was written into them.
fn before_places() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/before-places")
}

/// The same for stars and tags.
fn before_marks() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/before-marks")
}

/// Where the originals of photos edited in their place are kept.
fn originals() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/originals")
}

/// Saves what the editor did: the whole photo is made again from the original, at full size.
fn save_edit(s: &mut State, ui: &PhotosWindow, file: PathBuf, edit: Edit, copy: bool) {
    if s.loose.is_some() {
        return loose::save(s, ui, file, edit);
    }
    s.asked_for = s.viewing.map(|i| s.items[i].id).into_iter().collect();
    let target = targets(s).pop().filter(|t| {
        let at = t.root.join(&t.path);
        at == file
            || crate::online::far(&at).and_then(|f| crate::online::kept(&f)) == Some(file.clone())
    });
    let Some(t) = target.filter(|_| !ui.get_busy()) else {
        crate::editor::failed(
            ui,
            &tr!("That can't be saved just now. Try again in a moment."),
        );
        return;
    };
    change(s, ui, move |lib| {
        let read = changes::content(&file);
        let made = match save::finish(&file, &edit) {
            Ok(m) => m,
            Err(e) => return (Change::Moved(Vec::new()), Some(e)),
        };
        // (only a picture of the same kind may take a photo's place: never a RAW's, whoever asks)
        let copy = copy || !save::same_kind(&file);
        let done = if copy {
            changes::save_copy(lib, t, &made.bytes, made.ext)
        } else {
            changes::save_over_read(lib, t, &made.bytes, &originals(), read)
        };
        if !done.0.is_empty() {
            *SAID.lock().unwrap_or_else(|e| e.into_inner()) = lost(&made, copy);
        }
        done
    });
}

/// What a file with an edit in it doesn't have any more, in words.
fn lost(made: &save::Finished, copy: bool) -> String {
    let mut lost = Vec::new();
    if made.hdr_lost {
        lost.push(if copy {
            tr!("The copy isn't HDR any more; the original still is.")
        } else {
            tr!("It isn't HDR any more; “Back to the original” brings that back.")
        });
    }
    if made.depth_lost {
        lost.push(if copy {
            tr!("The copy has 8 bits a colour; the original still has 16.")
        } else {
            tr!("It has 8 bits a colour now; “Back to the original” brings 16 back.")
        });
    }
    if made.video_lost {
        lost.push(if copy {
            tr!("The copy has no short video in it; the original still does.")
        } else {
            tr!("Its short video isn't in it any more; “Back to the original” brings it back.")
        });
    }
    lost.join(" ")
}

/// More to say about a change that worked.
static SAID: Mutex<String> = Mutex::new(String::new());

/// The photo's content is another one now: nothing made of the old one is used again.
fn changed_inside(s: &mut State, these: &[Target]) {
    let these: HashSet<(&str, &str)> = (these.iter())
        .map(|t| (t.account.as_str(), t.path.as_str()))
        .collect();
    if these.is_empty() {
        return;
    }
    let ids: HashSet<i64> = (s.all.iter())
        .filter(|i| these.contains(&(i.account.as_str(), i.path.as_str())))
        .map(|i| i.id)
        .collect();
    for id in &ids {
        s.images.remove(id);
        s.small.remove(id);
        s.asked.remove(id);
    }
    // (once for all of them: each look through the library takes a moment)
    marks::after_edits(s, &ids);
}

/// "340 KB", "2.4 MB", "1.3 GB".
fn how_big(bytes: u64) -> String {
    match bytes as f64 {
        b if b < 950_000.0 => format!("{:.0} KB", (b / 1e3).ceil()),
        b if b < 950_000_000.0 => format!("{:.1} MB", b / 1e6),
        b => format!("{:.1} GB", b / 1e9),
    }
}

/// 75.4 -> "1:15".
fn clock(seconds: f64) -> String {
    let s = seconds.round() as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s % 3600 / 60, s % 60),
    }
}

fn album_name(s: &State, id: i64) -> String {
    match id {
        0 => tr!("Favourites"),
        ON_THIS_DAY => s.memory_open.name.clone(),
        ON_PRIVATE => tr!("Private"),
        ON_RECEIPTS => tr!("Receipts"),
        ON_THE_MAP => {
            let mut towns: HashMap<&str, usize> = HashMap::new();
            for t in s.atlas.inside.iter().filter_map(|i| s.towns.get(i)) {
                *towns.entry(t).or_default() += 1;
            }
            let most = towns
                .into_iter()
                .max_by_key(|&(t, n)| (n, std::cmp::Reverse(t)));
            most.map_or(tr!("On the map"), |t| t.0.to_string())
        }
        _ => s
            .albums
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.name.clone())
            .unwrap_or_default(),
    }
}

fn person_named(s: &State, id: i64) -> bool {
    s.people.iter().any(|p| p.id == id && !p.name.is_empty())
}

fn person_name(s: &State, id: i64) -> String {
    s.people
        .iter()
        .find(|p| p.id == id && !p.name.is_empty())
        .map_or(tr!("this person"), |p| p.name.clone())
}

/// Looks for faces in what's new, when People is on. What comes of it is shown as it comes.
/// The accounts and folders, as those who look at the photos want them.
fn looked_in(s: &State) -> Vec<people::Place> {
    let place = |(a, r): (&String, &PathBuf)| {
        let skip = s.skip.get(a).cloned().unwrap_or_default();
        (a.clone(), r.clone(), skip.into_iter().collect())
    };
    s.roots.iter().map(place).collect()
}

/// Shares results with your other computers, when that's on, and then goes on: what one of them
/// knows already isn't looked for here.
fn share_results(s: &State, then: impl FnOnce(&mut State, &PhotosWindow) + Send + 'static) {
    let places = looked_in(s);
    std::thread::spawn(move || {
        let got = crate::results::share(&library_file(), &places);
        if got.results {
            let _ = Library::open(&library_file()).and_then(|l| l.tell_kinds());
        }
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                then(s, ui);
                if got.results {
                    crate::content::more();
                }
                if got.results || got.came.people {
                    content_page::afresh(s, ui);
                    // (faces another computer found: who they are is sorted out here)
                    if got.came.people {
                        people::afresh();
                    }
                    start_people(s);
                }
            });
            took(got.came);
        });
    });
}

/// What was chosen on another computer is shown here too.
fn took(came: crate::library::choices::Came) {
    if !came.settings.is_empty() || !came.out.is_empty() {
        change_sources(|st, _| {
            for (name, v) in came.settings {
                crate::settings::take(st, &name, v);
            }
            for (id, folder, out) in came.out {
                let it = (id, folder);
                st.left_out.retain(|l| *l != it);
                if out {
                    st.left_out.push(it);
                }
            }
            None
        });
        with(|s, ui| {
            let st = crate::settings::load();
            s.memories_on = memories_wanted();
            ui.set_memories_on(!st.no_memories);
            s.ground = st.background;
            ground(s, ui);
            slideshow::set_seconds(ui, &st);
            albums::take_order(s, ui, &st);
            stacked::take(s, ui, &st);
        });
    }
    if came.choices {
        // (a password may have come with them, or gone)
        with(|_, ui| {
            ui.global::<H>()
                .set_there(quick(|l| l.password()).flatten().is_some());
        });
        load();
    }
}

/// Now and then: did something change here, or on another computer?
fn share_now_and_then(s: &mut State) {
    if s.shared.elapsed() < std::time::Duration::from_secs(10) || !s.loaded {
        return;
    }
    s.shared = std::time::Instant::now();
    let places = looked_in(s);
    std::thread::spawn(move || {
        if crate::results::wanted(&library_file(), &places) {
            let _ = slint::invoke_from_event_loop(|| {
                with(|s, _| share_results(s, |_, _| {}));
            });
        }
    });
}

fn find_people(s: &State) {
    // (what's asked for by a test's settings is only ever looked at in its own library)
    if !s.people_on {
        return;
    }
    share_results(s, |s, _| start_people(s));
}

fn start_people(s: &State) {
    // (turned off meanwhile)
    if !s.people_on {
        return;
    }
    people::start(library_file(), looked_in(s), |news| {
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| people_news(s, ui, news));
        });
    });
}

fn people_news(s: &mut State, ui: &PhotosWindow, news: News) {
    if !s.people_on {
        return;
    }
    let p = ui.global::<P>();
    p.set_fetched(match news {
        News::Fetching(far) => far,
        _ => -1.0,
    });
    let line = match news {
        News::ToGo(n) => tr!(
            "LOOKING FOR PEOPLE AND PETS, {} PHOTO TO GO"
                | "LOOKING FOR PEOPLE AND PETS, {} PHOTOS TO GO" % n,
            words::grouped(n)
        ),
        News::Waiting => tr!("WAITING UNTIL THIS PC IS PLUGGED IN"),
        News::Problem(why) => {
            // (it couldn't start: it can be tried again)
            if s.people.is_empty() {
                s.people_on = false;
            }
            p.set_problem(why.as_str().into());
            ui.set_note(why.into());
            ui.set_note_undo(false);
            String::new()
        }
        News::Found => {
            people_again(s, ui);
            return;
        }
        News::Done => {
            share_results(s, |_, _| {});
            String::new()
        }
        News::Fetching(_) => String::new(),
    };
    p.set_line(line.into());
    p.set_on(s.people_on);
}

/// People with only the photos that are shown, those in the most of them first.
fn only_shown(people: &mut Vec<Person>, shown: &HashSet<i64>, private: &HashSet<i64>) {
    people.retain_mut(|p| p.only(|i| shown.contains(&i) && !private.contains(&i)));
    people.sort_by_key(|p| std::cmp::Reverse(p.items.len()));
}

/// The people as they are now. The same face in another frame has its picture cut out again.
fn now_people(s: &mut State, now: Vec<Person>) {
    let was = std::mem::replace(&mut s.people, now);
    let was: HashMap<i64, [f32; 4]> = was.iter().map(|p| (p.picture(), p.face.2)).collect();
    for p in &s.people {
        let key = p.picture();
        if was.get(&key).is_some_and(|at| *at != p.face.2) {
            s.images.remove(&key);
            s.small.remove(&key);
            s.asked.remove(&key);
        }
    }
}

/// The groups changed: shows them as they are now.
fn people_again(s: &mut State, ui: &PhotosWindow) {
    known_changed();
    if let Ok(p) = Library::open(&library_file()).and_then(|l| l.people()) {
        now_people(s, p);
        only_shown(&mut s.people, &s.shown, &s.private.ids);
    }
    memories_again(s, ui);
    forget_texts(s);
    let gone = s
        .person
        .is_some_and(|p| !s.people.iter().any(|x| x.id == p));
    if gone {
        s.person = None;
        s.view = 3;
    }
    if gone || s.person.is_some() || !s.query.is_empty() {
        apply_filter(s);
        if s.viewing.is_none() && s.loose.is_none() && ui.get_viewing() {
            leave_photo(s, ui);
        }
    }
    if let Some(i) = s.viewing {
        let id = s.items[i].id;
        show_faces_here(s, ui, id);
    }
    show(s, ui);
}

/// How many photos someone without a name has to be in to be on the page: one that's in the
/// background of a photo or two isn't who you're looking for.
const OFTEN: usize = 3;

/// A face as the page shows it, asked for if it isn't there yet.
fn face_of(s: &mut State, id: i64, wanted: &mut Vec<(i64, PathBuf)>) -> Option<Folder> {
    let p = s.people.iter().find(|p| p.id == id)?;
    let key = p.picture();
    let n = p.items.len();
    let hidden = s.private.ids.contains(&p.face.1);
    let out = Folder {
        name: p.name.as_str().into(),
        count: words::counted(n as u64, 0).into(),
        a: s.images
            .get(&key)
            .filter(|_| !hidden)
            .cloned()
            .unwrap_or_default(),
        here: p.hidden,
        ..Folder::default()
    };
    if !s.images.contains_key(&key)
        && !s.asked.contains(&key)
        && let Some(i) = s.all.iter().find(|i| i.id == p.face.1)
        && let Some(root) = s.roots.get(&i.account)
    {
        wanted.push((key, root.join(&i.path)));
        s.asked.insert(key);
    }
    Some(out)
}

fn ask_for(s: &State, wanted: Vec<(i64, PathBuf)>) {
    let (q, cv) = &*s.queue;
    q.lock().unwrap().extend(wanted.into_iter().rev());
    cv.notify_all();
}

fn people_say(n: usize) -> String {
    tr!("{} PERSON" | "{} PEOPLE" % n, words::grouped(n))
}

fn pets_say(n: usize) -> String {
    tr!("{} PET" | "{} PETS" % n, words::grouped(n))
}

/// The People page: those with a name first, then the others, each by how often they're seen.
fn show_people(s: &mut State, ui: &PhotosWindow) {
    let seen = |p: &&Person| !p.name.is_empty() || p.items.len() >= OFTEN;
    let mut who: Vec<&Person> = s.people.iter().filter(seen).collect();
    let hidden = who.iter().filter(|p| p.hidden).count();
    who.retain(|p| s.hidden_too || !p.hidden);
    who.sort_by_key(|p| (p.hidden, p.name.is_empty(), p.kind != Kind::Person));
    let pets = who.iter().filter(|p| p.kind != Kind::Person).count();
    let count = match (who.len() - pets, pets) {
        (n, 0) => people_say(n),
        (0, n) => pets_say(n),
        (n, m) => format!("{}, {}", people_say(n), pets_say(m)),
    };
    let ids: Vec<i64> = who.into_iter().map(|p| p.id).collect();
    let mut wanted = Vec::new();
    let list: Vec<Folder> = ids
        .iter()
        .filter_map(|id| face_of(s, *id, &mut wanted))
        .collect();
    s.faces = ids;
    let p = ui.global::<P>();
    p.set_on(s.people_on);
    p.set_hidden(hidden as i32);
    p.set_count(count.into());
    p.set_show_hidden(s.hidden_too);
    ui.set_folders(ModelRc::new(VecModel::from(list)));
    ask_for(s, wanted);
}

/// Who is in the opened photo, in its details.
fn show_faces_here(s: &mut State, ui: &PhotosWindow, item: i64) {
    let ids: Vec<i64> = s
        .people
        .iter()
        .filter(|p| !p.hidden && p.items.contains(&item))
        .map(|p| p.id)
        .take(12)
        .collect();
    let of = |pet: bool| {
        let pets = |p: &Person| (p.kind != Kind::Person) == pet;
        (s.people.iter()).any(|p| pets(p) && p.items.contains(&item))
    };
    ui.global::<P>().set_person_here(of(false));
    ui.global::<P>().set_pet_here(of(true));
    let mut wanted = Vec::new();
    let list: Vec<Folder> = ids
        .iter()
        .filter_map(|id| face_of(s, *id, &mut wanted))
        .collect();
    s.faces_here = ids;
    s.faces_wait = list.iter().any(|f| f.a.size().width == 0);
    ui.global::<P>()
        .set_here(ModelRc::new(VecModel::from(list)));
    ask_for(s, wanted);
}

/// Two were taken for one in this photo: the one that was missed is to be clicked.
fn point_at(ui: &PhotosWindow, item: i64, pet: bool) {
    let known = quick(|l| l.faces_in(item)).unwrap_or_default();
    let known: Vec<FaceAt> = known
        .into_iter()
        .filter(|k| (k.2 != Kind::Person) == pet)
        .map(|(_, [x, y, w, h], _)| FaceAt { x, y, w, h })
        .collect();
    let p = ui.global::<P>();
    p.set_known(ModelRc::new(VecModel::from(known)));
    p.set_pointing(if pet { 2 } else { 1 });
}

fn pointed(s: &mut State, ui: &PhotosWindow, at: (f32, f32)) {
    let p = ui.global::<P>();
    let pet = p.get_pointing() == 2;
    p.set_pointing(0);
    if !s.people_on {
        return;
    }
    let Some(it) = s.viewing.and_then(|i| s.items.get(i)) else {
        return;
    };
    let Some(root) = s.roots.get(&it.account) else {
        return;
    };
    let (item, file) = (it.id, root.join(&it.path));
    ui.set_note(tr!("One moment…").into());
    ui.set_note_undo(false);
    std::thread::spawn(move || {
        let done = people::point_out(&library_file(), item, &file, pet, at);
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                // (People was turned off meanwhile, and forgot it all)
                if !s.people_on {
                    return;
                }
                let text = match done {
                    Ok(Some(before)) => {
                        s.done.push(Change::People(before));
                        ui.set_note_undo(true);
                        if pet {
                            tr!("These are two pets")
                        } else {
                            tr!("These are two people")
                        }
                    }
                    Ok(None) => tr!("This photo can't be read."),
                    Err(e) => tr!("That didn't work: {}", e),
                };
                ui.set_note(text.into());
                people_again(s, ui);
            });
        });
    });
}

fn open_person(s: &mut State, ui: &PhotosWindow, id: i64) {
    s.person = Some(id);
    s.album = None;
    s.filter = None;
    from_the_top(s, ui);
}

/// "Who is this?", with the names there are.
fn ask_who(s: &mut State, ui: &PhotosWindow, id: i64) {
    s.asked_for = vec![id];
    let named = person_named(s, id);
    ui.set_ask_title(
        if named {
            tr!("Another name")
        } else {
            tr!("Who is this?")
        }
        .into(),
    );
    ui.set_ask_text(
        tr!("If it's someone with a name already, pick them: their photos go together.").into(),
    );
    ui.set_ask_error("".into());
    let name = if named {
        person_name(s, id)
    } else {
        String::new()
    };
    ui.set_ask_name(name.into());
    offer_people(s, ui, "");
    ui.set_ask(6);
}

fn offer_people(s: &State, ui: &PhotosWindow, typed: &str) {
    let t = typed.trim().to_lowercase();
    let this = s.asked_for.first();
    // (people for a person, pets for a pet)
    let pet = |p: &Person| p.kind != Kind::Person;
    let is = s
        .people
        .iter()
        .find(|p| Some(&p.id) == this)
        .is_some_and(pet);
    let mut names: Vec<slint::SharedString> = s
        .people
        .iter()
        .filter(|p| !p.name.is_empty() && Some(&p.id) != this && pet(p) == is)
        .filter(|p| p.name.to_lowercase().contains(&t))
        .map(|p| p.name.as_str().into())
        .collect();
    names.sort();
    very_one_first(&mut names, typed);
    ui.set_ask_new("".into());
    ui.set_ask_folders(ModelRc::new(VecModel::from(names)));
}

/// Changes who is who, with a way back.
/// How it was before, and which number someone has now who had another one.
type Marked = (crate::library::people::Before, Option<(i64, i64)>);

fn mark_people(
    s: &mut State,
    ui: &PhotosWindow,
    say: &str,
    make: impl FnOnce(&Library) -> rusqlite::Result<Marked>,
) {
    match Library::open(&library_file()).and_then(|l| make(&l)) {
        Ok((before, now)) => {
            if let Some((_, to)) = now.filter(|n| s.person == Some(n.0)) {
                s.person = Some(to);
            }
            s.done.push(Change::People(before));
            ui.set_note(say.into());
            ui.set_note_undo(true);
        }
        Err(e) => {
            ui.set_note(tr!("That didn't work: {}", e).into());
            ui.set_note_undo(false);
        }
    }
    people_again(s, ui);
}

/// Turns People off and forgets everything about faces.
fn people_off(s: &mut State, ui: &PhotosWindow) {
    known_changed();
    ui.invoke_end_ask();
    s.people_on = false;
    s.people.clear();
    s.done.retain(|c| !matches!(c, Change::People(_)));
    let mut of_one = s.person.take().is_some();
    if s.memory_open.person {
        if s.album == Some(ON_THIS_DAY) {
            s.album = None;
            of_one = true;
        }
        s.memory_open = Default::default();
    }
    memories_again(s, ui);
    s.images.retain(|id, _| *id >= people::FACES);
    s.small.retain(|id, _| *id >= people::FACES);
    s.asked.retain(|id| *id >= people::FACES);
    forget_texts(s);
    if of_one || !s.query.is_empty() {
        apply_filter(s);
    }
    let mut st = crate::settings::load();
    st.people = false;
    crate::settings::save(&st);
    ui.global::<P>().set_line("".into());
    ui.global::<P>().set_on(false);
    let p = ui.global::<P>();
    p.set_here(ModelRc::new(VecModel::from(Vec::new())));
    p.set_person_here(false);
    p.set_pet_here(false);
    p.set_pointing(0);
    show(s, ui);
    std::thread::spawn(|| {
        let done = people::forget(&library_file());
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                // (turned on again meanwhile: from the start)
                if s.people_on {
                    return find_people(s);
                }
                let text = match done {
                    Ok(()) => tr!("People is off. Every face and name is forgotten"),
                    Err(e) => tr!("Some of it couldn't be removed: {}", e),
                };
                ui.set_note(text.into());
                ui.set_note_undo(false);
            });
        });
    });
}

/// Changes favourites or albums (at once: it's only a note in a small file), with a way back.
fn mark(
    s: &mut State,
    ui: &PhotosWindow,
    say: impl FnOnce(usize) -> String,
    make: impl FnOnce(&Library) -> rusqlite::Result<Change>,
) {
    match Library::open(&library_file()).and_then(|l| make(&l)) {
        Ok(mut c) => {
            let n = c.len();
            if n > 0 {
                marks::into_files(s, &mut c);
                s.done.push(c);
            }
            ui.set_note(say(n).into());
            ui.set_note_undo(n > 0);
        }
        Err(e) => {
            ui.set_note(tr!("That didn't work: {}", e).into());
            ui.set_note_undo(false);
        }
    }
    marks_changed(s, ui);
}

fn marks_changed(s: &mut State, ui: &PhotosWindow) {
    known_changed();
    if let Ok(l) = Library::open(&library_file()) {
        // (one that can't be read just now stays as it was)
        s.hearts = l.hearts().unwrap_or(std::mem::take(&mut s.hearts));
        s.marks = l.marks().unwrap_or(std::mem::take(&mut s.marks));
        s.albums = l.albums().unwrap_or(std::mem::take(&mut s.albums));
    }
    reading_page::marks_changed(s);
    // (a year's favourites, and which photo is on a card)
    memories_again(s, ui);
    albums::shelves(s);
    tidy::refresh(s, ui);
    if s.album.is_some() || s.stars > 0 || s.category > 0 {
        apply_filter(s);
        // (the photo being viewed was taken out: back to the album)
        if s.viewing.is_none() && s.loose.is_none() && ui.get_viewing() {
            leave_photo(s, ui);
        }
    }
    if let Some(i) = s.viewing {
        ui.set_v_heart(s.hearts.contains(&s.items[i].id));
        marks::here(s, ui, s.items[i].id);
    }
    show(s, ui);
}

/// A favourite, or no longer. With several of which some aren't: all of them are.
fn heart(s: &mut State, ui: &PhotosWindow, id: i32) {
    let ids = about(s, ui, i64::from(id));
    let on = !ids.iter().all(|i| s.hearts.contains(i));
    mark(
        s,
        ui,
        |n| match (on, n) {
            (true, 1) => tr!("Added to your favourites"),
            (true, n) => tr!("{} added to your favourites", words::photos(n)),
            (false, 1) => tr!("Not a favourite any more"),
            (false, n) => tr!("{} taken out of your favourites", words::photos(n)),
        },
        |l| Ok(Change::Hearts(l.set_hearts(&ids, on)?, on)),
    );
}

/// The albums with what's typed in their name, and that as a new one if there's none called so.
fn offer_albums(s: &State, ui: &PhotosWindow, typed: &str) {
    let t = typed.trim().to_lowercase();
    let mut names: Vec<slint::SharedString> = s
        .albums
        .iter()
        // (one a search fills takes none by hand)
        .filter(|a| a.rule.is_none() && a.name.to_lowercase().contains(&t))
        .map(|a| a.name.as_str().into())
        .collect();
    very_one_first(&mut names, typed);
    let new = !t.is_empty() && !s.albums.iter().any(|a| a.name.to_lowercase() == t);
    ui.set_ask_new(if new { typed.trim() } else { "" }.into());
    ui.set_ask_folders(ModelRc::new(VecModel::from(names)));
}

/// Puts what was asked about in the album called so, which is made if there's none.
fn into_album(s: &mut State, ui: &PhotosWindow, name: &str) {
    let name = name.trim().to_string();
    if name.is_empty() {
        return;
    }
    // (its very name first, else the same one in other capitals)
    let low = name.to_lowercase();
    let there = s
        .albums
        .iter()
        .find(|a| a.name == name)
        .or_else(|| s.albums.iter().find(|a| a.name.to_lowercase() == low))
        .filter(|a| a.rule.is_none())
        .map(|a| a.id);
    let ids = std::mem::take(&mut s.asked_for);
    let said = name.clone();
    mark(
        s,
        ui,
        |n| match n {
            0 => tr!("Already in “{}”", said),
            n => tr!("{} added to “{}”", words::photos(n), said),
        },
        |l| {
            let album = there.map_or_else(|| l.new_album(&name), Ok)?;
            Ok(Change::Album(
                album,
                l.set_in_album(album, &ids, true)?,
                true,
            ))
        },
    );
    ui.invoke_end_ask();
    s.selected.clear();
    show(s, ui);
}

/// Makes a change off the window's thread, then shows what became of it.
fn change(
    s: &mut State,
    ui: &PhotosWindow,
    make: impl FnOnce(&Library) -> changes::Outcome + Send + 'static,
) {
    if still_busy(ui) {
        return;
    }
    ui.set_busy(true);
    let from_viewer = s.viewing;
    let lot = s.lot.clone();
    // (before and after: a scan that ends in between must look again too)
    CHANGES.fetch_add(1, Ordering::AcqRel);
    let (working, turn) = (Working::new(), Turn::take());
    std::thread::spawn(move || {
        turn.wait();
        let done = Library::open(&library_file())
            .map_err(|e| e.to_string())
            .and_then(|lib| carefully(|| make(&lib)));
        drop(turn);
        drop(working);
        CHANGES.fetch_add(1, Ordering::AcqRel);
        let _ = slint::invoke_from_event_loop(move || {
            with(|_, ui| ui.set_busy(PLACING.load(Ordering::Acquire) > 0));
            let (change, problem) = match done {
                Ok(d) => d,
                Err(e) => (Change::Moved(Vec::new()), Some(e)),
            };
            let n = change.things();
            if n == 0 {
                // (nothing changed: the question stays, with the reason; there already: it goes)
                let failed = problem.is_some();
                with(|_, ui| match problem {
                    Some(p) if ui.get_editing() => crate::editor::failed(ui, &p),
                    Some(p) if ui.get_ask() == 0 => {
                        ui.set_note(p.into());
                        ui.set_note_undo(false);
                    }
                    Some(p) => ui.set_ask_error(p.into()),
                    None => ui.invoke_end_ask(),
                });
                // (it may be gone from OneDrive already: then it isn't shown any more either)
                if failed {
                    load_then(|_, _| {});
                }
                return;
            }
            let deleted = matches!(change, Change::Deleted(_) | Change::DeletedOnline(..));
            // (what Microsoft doesn't let Photos get back isn't offered)
            let undoable = match &change {
                Change::DeletedOnline(here, far) => {
                    !here.is_empty() || far.iter().any(|f| crate::online::can_restore(&f.1.account))
                }
                _ => true,
            };
            let stays = |t: &Target, was: &str| folder_of(&t.path) == folder_of(was);
            let mut text = match (deleted, n) {
                (true, 1) => tr!("Deleted"),
                (true, n) => tr!("{} deleted", n),
                (false, 1) => match &change {
                    Change::Moved(v) => {
                        let (now, was) = (&v[0].0.path, &v[0].1);
                        if folder_of(now) == folder_of(was) {
                            tr!("Renamed")
                        } else {
                            tr!("Moved")
                        }
                    }
                    Change::MovedOnline(v, f) => {
                        let one = v.first().map(|m| (&m.0.path, &m.1));
                        let one = one.or(f.first().map(|m| (&m.0.path, &m.1)));
                        match one {
                            Some((now, was)) if folder_of(now) != folder_of(was) => tr!("Moved"),
                            _ => tr!("Renamed"),
                        }
                    }
                    Change::Made(t) | Change::MadeOnline(t, _) => {
                        tr!("Saved as {}", name_in(&t.path))
                    }
                    Change::Edited(..) | Change::EditedOnline(..) => tr!("Saved"),
                    Change::Many(_) => tr!("{} edited", words::photos(1)),
                    _ => String::new(),
                },
                (false, n) => match &change {
                    Change::Many(_) => tr!("{} edited", words::photos(n)),
                    Change::Moved(v) if v.iter().all(|m| stays(&m.0, &m.1)) => {
                        tr!("{} renamed", n)
                    }
                    Change::MovedOnline(v, f)
                        if v.iter().all(|m| stays(&m.0, &m.1))
                            && f.iter().all(|m| stays(&m.0, &m.1)) =>
                    {
                        tr!("{} renamed", n)
                    }
                    _ => tr!("{} moved", n),
                },
            };
            if let Some(p) = problem {
                text.push_str(&tr!(". Not all of them: {}", p));
            }
            let said = std::mem::take(&mut *SAID.lock().unwrap_or_else(|e| e.into_inner()));
            if !said.is_empty() {
                text = format!("{text}. {said}");
            }
            let (new, edited) = written(&change);
            // (one by itself is looked at next)
            let made = (!matches!(change, Change::Many(_)))
                .then(|| new.first().cloned())
                .flatten();
            with(|s, ui| {
                if ui.get_editing() {
                    crate::editor::close(ui);
                }
                changed_inside(s, &edited);
                for t in &new {
                    private_place::made(s, t);
                }
                // (what can't be taken back would be in the way of what was done before it)
                let mut change = change;
                if let Change::DeletedOnline(_, far) = &mut change {
                    far.retain(|f| crate::online::can_restore(&f.1.account));
                }
                if !change.is_empty() {
                    s.done.push(change);
                }
                if deleted {
                    s.selected.clear();
                    s.picked_last = None;
                }
                ui.set_note(text.into());
                ui.set_note_undo(undoable);
                ui.invoke_end_ask();
            });
            // (gone back to the photos, or on to another one, while it was being done: that stays)
            let still =
                with(|s, _| from_viewer.is_some() && s.viewing == from_viewer) == Some(true);
            load_then(move |s, ui| {
                // (an edited copy: it's the one to look at now)
                if let Some(t) = &made
                    && still
                    && let Some(i) = s
                        .items
                        .iter()
                        .position(|i| i.account == t.account && i.path == t.path)
                {
                    return open(s, ui, i);
                }
                if let Some(lot) = lot {
                    // (one of the duplicates being looked at: on with the rest of them)
                    if deleted {
                        if still {
                            copies_page::look(s, ui, lot, None);
                        }
                        return;
                    }
                }
                match from_viewer {
                    // (the one being viewed is gone: the next one, as when going through them)
                    Some(i) if deleted && still && !s.items.is_empty() => {
                        open(s, ui, i.min(s.items.len() - 1))
                    }
                    Some(_) if s.viewing.is_some() => {
                        if let Some(i) = s.viewing {
                            open(s, ui, i);
                        }
                    }
                    _ => {}
                }
            });
        });
    });
}

/// The copies a change made, and the photos that have another content since.
fn written(change: &Change) -> (Vec<Target>, Vec<Target>) {
    match change {
        Change::Made(t) | Change::MadeOnline(t, _) => (vec![t.clone()], vec![]),
        Change::Edited(t, ..) | Change::EditedOnline(t, ..) => (vec![], vec![t.clone()]),
        Change::Many(all) => {
            all.iter()
                .map(written)
                .fold((vec![], vec![]), |(mut a, mut b), (c, d)| {
                    a.extend(c);
                    b.extend(d);
                    (a, b)
                })
        }
        _ => (vec![], vec![]),
    }
}

/// Takes the last change back.
fn undo(s: &mut State, ui: &PhotosWindow) {
    if still_busy(ui) {
        return;
    }
    if let Some(last) = s.done.pop() {
        take_back(ui, last, true);
    }
}

/// `again`: what couldn't be taken back this time stays the last change.
fn take_back(ui: &PhotosWindow, last: Change, again: bool) {
    ui.set_busy(true);
    CHANGES.fetch_add(1, Ordering::AcqRel);
    let placed = matches!(last, Change::Places(..));
    let added = matches!(last, Change::Added(..));
    let edited = written(&last).1;
    let many = matches!(last, Change::Many(_));
    let marked = match &last {
        Change::Marked(b) if b.in_files => b.known.clone(),
        _ => Vec::new(),
    };
    let (working, turn) = (Working::new(), Turn::take());
    std::thread::spawn(move || {
        let _working = working;
        turn.wait();
        let lib = match Library::open(&library_file()) {
            Ok(l) => l,
            Err(e) => {
                let _ = slint::invoke_from_event_loop(move || {
                    with(|s, ui| {
                        s.done.extend(again.then_some(last));
                        ui.set_busy(false);
                        ui.set_note(e.to_string().into());
                    });
                });
                return;
            }
        };
        let (things, all) = (last.things(), last.len());
        let done = carefully(|| changes::undo(&lib, last, &files::home_trash()));
        drop(turn);
        CHANGES.fetch_add(1, Ordering::AcqRel);
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                ui.set_busy(PLACING.load(Ordering::Acquire) > 0);
                ui.set_note_undo(false);
                let (back, left) = match done {
                    Ok(d) => d,
                    Err(e) => return ui.set_note(e.into()),
                };
                let back = if left.is_none() { things } else { back };
                let text = match (&left, back) {
                    (None, n) if added => tr!("Taken out again: {}", words::grouped(n)),
                    (None, 1) => tr!("It's back as it was"),
                    (None, n) if many => tr!("{} are back as they were", words::photos(n)),
                    (None, n) => tr!("{} are back where they were", n),
                    (Some((_, why)), n) => {
                        tr!("{} couldn't be put back: {}", all.saturating_sub(n), why)
                    }
                };
                let left = left.map(|l| l.0).filter(|l| again && !l.is_empty());
                s.done.extend(left);
                ui.set_note(text.into());
                marks::back_in_files(s, marked);
            });
            with(|s, _| {
                changed_inside(s, &edited);
            });
            load_then(move |s, ui| {
                if s.view == 4 {
                    look_in_bin(s);
                }
                copies_page::again(s, ui);
                if (!edited.is_empty() || placed)
                    && let Some(i) = s.viewing
                {
                    open(s, ui, i);
                }
            });
        });
    });
}

/// A row height the timeline can have.
fn row_height(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(90.0, 560.0)
    } else {
        layout::TARGET
    }
}

/// Where a point of the timeline is after a new layout: the photo that was there stays there.
fn follow(old: &layout::Layout, new: &layout::Layout, y: f32) -> f32 {
    // (tiles come in order, row by row)
    let i = old.tiles.partition_point(|t| t.y + t.h < y);
    let Some((a, b)) = old.tiles.get(i).zip(new.tiles.get(i)) else {
        return y;
    };
    // (above the photo, on its day's heading: the same distance above)
    let part = (y - a.y) / a.h.max(1.0);
    b.y + if part < 0.0 { y - a.y } else { part * b.h }
}

/// Zooms the timeline: `by` 0 is back to the usual size. What's at `y` (from the timeline's top)
/// stays there.
fn zoom_timeline(s: &mut State, ui: &PhotosWindow, by: f32, y: f32) {
    let row = row_height(if by == 0.0 {
        layout::TARGET
    } else {
        s.row * by
    });
    if row == s.row {
        return;
    }
    s.row = row;
    let old = std::mem::take(&mut s.layout);
    relayout(s);
    let top = if s.scroll <= 0.0 {
        // (at the very top it stays at the top)
        0.0
    } else {
        follow(&old, &s.layout, s.scroll + y) - y
    };
    let most = (s.layout.height + 140.0 - (ui.get_win_height() - ui.get_grid_top())).max(0.0);
    s.scroll = top.clamp(0.0, most);
    // (the length first: a place beyond the old one would be cut to it)
    ui.set_content_height(s.layout.height + 140.0);
    ui.set_scroll_y(-s.scroll);
    show(s, ui);
    // saved a moment after the last step
    thread_local!(static SAVE: slint::Timer = slint::Timer::default());
    SAVE.with(|t| {
        t.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_millis(600),
            move || {
                let mut st = crate::settings::load();
                st.row = Some(row);
                crate::settings::save(&st);
            },
        )
    });
}

/// The album that's made of today's memories.
const ON_THIS_DAY: i64 = -2;
/// Another: the photos of one spot on the Map page.
const ON_THE_MAP: i64 = -3;
/// And the private place, while it's open.
const ON_PRIVATE: i64 = -4;
/// The receipts among them, when the words in photos are read. (-5: `albums::FILLS_ITSELF`)
const ON_RECEIPTS: i64 = -6;
/// How much room the row of memories takes above the timeline.
const MEMORIES: f32 = 216.0;

/// What the memories are made from, to look for them on a thread of their own: with a big library
/// that takes longer than a frame.
struct MadeFrom {
    /// Each photo: which, when, whether it says so itself, and whether you love it.
    photos: Vec<(i64, NaiveDate, bool, bool)>,
    placed: HashMap<i64, Placed>,
    people: Vec<(String, HashSet<i64>)>,
    today: NaiveDate,
}

impl MadeFrom {
    fn new(s: &State) -> Self {
        let loved =
            |id: &i64| s.hearts.contains(id) || s.marks.stars.get(id).is_some_and(|n| *n >= 4);
        let all = s.all.iter();
        let people = s.people.iter().filter(|p| s.people_on && !p.hidden);
        MadeFrom {
            photos: all
                .map(|i| {
                    let day = local_time(i.when).date_naive();
                    (i.id, day, i.dated, loved(&i.id))
                })
                .collect(),
            placed: s.placed.clone(),
            people: people
                .filter(|p| !p.name.is_empty())
                .map(|p| (p.name.clone(), p.items.clone()))
                .collect(),
            today: s.today,
        }
    }

    fn trips(&self) -> Vec<Memory> {
        crate::memories::all_trips(&self.with_places(), self.today)
    }

    fn with_places(&self) -> Vec<crate::memories::Photo<'_>> {
        self.photos
            .iter()
            .map(|&(id, day, dated, loved)| {
                let placed = self.placed.get(&id);
                crate::memories::Photo {
                    id,
                    day,
                    dated,
                    at: placed.map(|p| p.0),
                    place: placed.map_or("", |p| &p.1),
                    loved,
                }
            })
            .collect()
    }

    fn look(&self) -> (Vec<Memory>, bool) {
        let days = self.photos.iter().map(|p| (p.0, p.1));
        let (mut memories, exact) = crate::memories::of(days, self.today);
        let photos = self.with_places();
        let people: Vec<(&str, &HashSet<i64>)> =
            self.people.iter().map(|(n, p)| (n.as_str(), p)).collect();
        let more = crate::memories::more(&photos, &people, self.today);
        // (today's date first, but not all of the row: the others come after two years of it)
        let at = memories.len().min(2);
        memories.splice(at..at, more);
        (memories, exact)
    }
}

/// Looks for them at once: for when everything is made again anyway.
fn find_memories(s: &mut State) {
    s.memories_gen += 1;
    let found = MadeFrom::new(s).look();
    take_memories(s, found);
}

fn take_memories(s: &mut State, (memories, exact): (Vec<Memory>, bool)) {
    s.memories = memories;
    s.memories_exact = exact;
    let ids: HashSet<i64> = s
        .memories
        .iter()
        .flat_map(|m| m.items.iter().copied())
        .collect();
    let them = s.all.iter().filter(|i| ids.contains(&i.id));
    s.memory_items = them.map(|i| (i.id, i.clone())).collect();
}

/// What they're made from changed: names, places, people, favourites. They're looked for beside
/// the window's thread, one time after the other, and only shown when they're others.
fn memories_again(s: &mut State, ui: &PhotosWindow) {
    if !s.loaded {
        return;
    }
    // (someone who isn't known any more is off the row at once)
    if s.memories.iter().any(|m| gone_from(s, m)) {
        let was = memories_shown(s);
        let mut left = std::mem::take(&mut s.memories);
        left.retain(|m| !gone_from(s, m));
        s.memories = left;
        if was != memories_shown(s) {
            memories_changed(s, ui);
        }
    }
    s.memories_gen += 1;
    if s.memories_busy {
        return;
    }
    s.memories_busy = true;
    let (from, asked) = (MadeFrom::new(s), s.memories_gen);
    std::thread::spawn(move || {
        let found = from.look();
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                s.memories_busy = false;
                if s.memories_gen != asked {
                    return memories_again(s, ui);
                }
                if (&found.0, found.1) == (&s.memories, s.memories_exact) {
                    return;
                }
                let was = memories_shown(s);
                take_memories(s, found);
                if was != memories_shown(s) {
                    memories_changed(s, ui);
                } else {
                    show_memories(s, ui);
                }
            });
        });
    });
}

/// A memory of someone who isn't known (by that name) any more.
fn gone_from(s: &State, m: &Memory) -> bool {
    let known = |name: &str| s.people_on && s.people.iter().any(|p| !p.hidden && p.name == name);
    matches!(&m.what, What::Person(name, ..) if !known(name))
}

/// What a card says: its title, and a second line about it.
fn memory_words(what: &What, exact: bool) -> (String, Option<String>) {
    let years = |a: &i32, b: &i32| format!("{a} – {b}");
    match what {
        What::Years(n) if exact => (
            tr!("On this day, {n} year ago" | "On this day, {n} years ago" % *n),
            None,
        ),
        What::Years(n) => (tr!("{n} year ago" | "{n} years ago" % *n), None),
        What::Trip(place, a, b) => (tr!("Trip: {}", place), Some(words::span(a, b))),
        What::Person(name, a, b) => (tr!("{} through the years", name), Some(years(a, b))),
        What::Again(place, a, b) => (tr!("Back in {}", place), Some(years(a, b))),
        What::BigDay(d, place) => (
            tr!("A big day"),
            Some(if place.is_empty() {
                words::date(d)
            } else {
                format!("{}, {place}", words::date(d))
            }),
        ),
        What::Month(m) => (tr!("{} in earlier years", words::month(*m)), None),
        What::Best(y) => (tr!("Your favourites of {}", y), None),
    }
}

/// They're wanted, and weren't put away today.
fn memories_wanted() -> bool {
    let st = crate::settings::load();
    let today = Local::now().date_naive().to_string();
    !st.no_memories && st.memories_seen.as_deref() != Some(&today)
}

/// The row of memories is there: over all of Moments only, never over a search, a filter or an album.
fn memories_shown(s: &State) -> bool {
    s.memories_on
        && !s.memories.is_empty()
        && s.items_of.is_none()
        && s.filter.is_none()
        && s.album.is_none()
        && s.person.is_none()
        && s.kind == 0
        && s.stars == 0
        && s.category == 0
        && s.only.is_none()
        && s.query.is_empty()
}

/// After midnight: another day's.
fn new_day(s: &mut State, ui: &PhotosWindow) {
    let today = Local::now().date_naive();
    if today == s.today || !s.loaded {
        return;
    }
    s.today = today;
    find_memories(s);
    s.memories_on = memories_wanted();
    memories_changed(s, ui);
}

/// The row came or went: what's being looked at stays where it is.
fn memories_changed(s: &mut State, ui: &PhotosWindow) {
    let height = s.layout.height;
    relayout(s);
    if s.scroll > 0.0 {
        s.scroll = (s.scroll + s.layout.height - height).max(0.0);
    }
    ui.set_content_height(s.layout.height + 140.0);
    ui.set_scroll_y(-s.scroll);
    show(s, ui);
}

/// The cards: the latest years, as many as fit side by side.
fn show_memories(s: &mut State, ui: &PhotosWindow) {
    if !memories_shown(s) || s.view != 0 || s.scale > 0 {
        ui.set_memories(ModelRc::default());
        return;
    }
    let most = ((s.width + 12.0) / 244.0).max(1.0) as usize;
    let mut cards = Vec::new();
    let mut wanted = Vec::new();
    for m in s.memories.iter().take(most) {
        let of = || m.items.iter().filter_map(|id| s.memory_items.get(id));
        // (one you love, else a photo rather than a video)
        let cover = of()
            .find(|i| s.hearts.contains(&i.id))
            .or_else(|| of().find(|i| !i.video))
            .or_else(|| of().next());
        let Some(cover) = cover else { continue };
        let img = s.images.get(&cover.id).cloned();
        if img.is_none()
            && !s.asked.contains(&cover.id)
            && let Some(root) = s.roots.get(&cover.account)
        {
            wanted.push((cover.id, root.join(&cover.path)));
        }
        let (v, p): (Vec<&Item>, Vec<&Item>) = of().partition(|i| i.video);
        let (title, line) = memory_words(&m.what, s.memories_exact);
        let line = match m.what {
            What::Years(_) => of().find_map(|i| s.towns.get(&i.id)).cloned(),
            _ => line,
        };
        let count = words::photos_and_videos(p.len(), v.len());
        cards.push(MemoryCard {
            loaded: img.is_some(),
            img: img.unwrap_or_default(),
            title: title.into(),
            about: line
                .into_iter()
                .chain([count])
                .collect::<Vec<_>>()
                .join(" · ")
                .into(),
        });
    }
    for w in &wanted {
        s.asked.insert(w.0);
    }
    if !wanted.is_empty() {
        ask_for(s, wanted);
    }
    ui.set_memories_title(
        if s.memories.iter().any(|m| !matches!(m.what, What::Years(_))) {
            tr!("MEMORIES")
        } else if s.memories_exact {
            tr!("ON THIS DAY")
        } else {
            tr!("AROUND THIS DAY")
        }
        .into(),
    );
    ui.set_memories(ModelRc::new(VecModel::from(cards)));
}

/// A card was clicked: a trip and the like by itself, or that day in every year, at the one that
/// was clicked.
fn open_memory(s: &mut State, ui: &PhotosWindow, i: usize) {
    let Some(m) = s.memories.get(i) else { return };
    let first = m.items.first().copied();
    let person = matches!(m.what, What::Person(..));
    let (items, name) = if let What::Years(_) = m.what {
        let years = s
            .memories
            .iter()
            .filter(|m| matches!(m.what, What::Years(_)));
        let all = years.flat_map(|m| m.items.iter().copied()).collect();
        (all, tr!("On this day"))
    } else {
        let name = memory_words(&m.what, false).0;
        (m.items.iter().copied().collect(), name)
    };
    s.memory_open = std::rc::Rc::new(crate::history::Opened {
        items,
        name,
        person,
    });
    s.album = Some(ON_THIS_DAY);
    from_the_top(s, ui);
    let at = first.and_then(|id| s.items.iter().position(|i| i.id == id));
    let y = at.and_then(|k| s.layout.labels.iter().rfind(|l| l.first <= k));
    if let Some(y) = y.map(|l| l.y) {
        go_to(s, ui, y.min(most_scroll(s, ui)));
    }
}

fn relayout(s: &mut State) {
    let ratios: Vec<f32> = s.items.iter().map(Item::ratio).collect();
    let days: Vec<i64> = s.items.iter().map(|i| day_key(i.when)).collect();
    s.layout = layout::justify(&ratios, &days, s.width, s.row);
    if memories_shown(s) {
        s.layout.lower(MEMORIES);
    }
    s.room_above = room_for_folders(s);
    s.layout.lower(s.room_above);
}

/// Puts what's on screen (and a screen either side) into the window, and asks for missing thumbnails.
fn show(s: &mut State, ui: &PhotosWindow) {
    if private_place::close(s) {
        // (the map may have been told of the private ones only)
        if s.view == 5 {
            map_page::look_afresh(s);
        }
        // (it comes back here)
        return settle(s, ui);
    }
    ui.global::<H>().set_open(s.private.open);
    items_of_page(s, ui);
    if s.view != 2 || !s.selected.is_empty() {
        s.folder_picks.clear();
    }
    ui.set_mixed(folder_page(s).is_some());
    ui.set_view(s.view);
    if s.view == 4 {
        let names: Vec<slint::SharedString> =
            onedrives(s).into_iter().map(|o| o.1.into()).collect();
        ui.set_bin_accounts(ModelRc::new(VecModel::from(names)));
    }
    ui.set_scale(if s.view == 0 { s.scale } else { 0 });
    if s.view == 0 && s.scale > 0 {
        s.groups = groups(&s.months, &s.items, s.scale == 2);
    }
    if s.view != 0 || s.scale > 0 {
        show_folders(s, ui);
    }
    let from = sources_by_name(s);
    let only = s
        .only
        .as_ref()
        .and_then(|a| from.iter().position(|(id, _)| id == a));
    let stars = match s.stars {
        5 => marks::line(5),
        n => marks::line(n) + if n > 0 { "+" } else { "" },
    };
    let category = match s.category {
        0 => String::new(),
        n => crate::engine::category::name(n % marks::NONE),
    };
    let name = [
        stars,
        category,
        only.map_or(String::new(), |i| from[i].1.clone()),
    ];
    ui.set_only_name(
        name.into_iter()
            .filter(|n| !n.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
            .into(),
    );
    ui.set_only_kind(s.kind);
    // (its numbers: 0 to 2 the kinds, which have buttons of their own, 4 to 8 the stars, 10 every source, 11 and up each of them)
    let row = |id: i32, text: &str, ticked: bool| MenuRow {
        id,
        text: text.into(),
        ticked,
        ..MenuRow::default()
    };
    let mut rows = Vec::new();
    for n in (1..=5u8).rev() {
        let text = if n < 5 {
            tr!("{} and up", marks::line(n))
        } else {
            marks::line(n)
        };
        rows.push(row(3 + i32::from(n), &text, s.stars == n));
    }
    rows.push(MenuRow {
        line: true,
        ..MenuRow::default()
    });
    // (below 0: its own menu)
    rows.push(row(-2, &tr!("Category…"), s.category > 0));
    if from.len() > 1 {
        rows.push(MenuRow {
            line: true,
            ..MenuRow::default()
        });
        rows.push(row(10, &tr!("Every account and folder"), only.is_none()));
        for (i, (_, name)) in from.iter().enumerate() {
            rows.push(row(11 + i as i32, name, only == Some(i)));
        }
    }
    rows.push(MenuRow {
        line: true,
        ..MenuRow::default()
    });
    rows.push(row(9, &tr!("Find duplicates…"), false));
    rows.push(row(3, &tr!("Tidy up…"), false));
    if slint::Model::iter(&ui.get_filter_rows()).ne(rows.iter().cloned()) {
        ui.set_filter_rows(ModelRc::new(VecModel::from(rows)));
    }
    let album = s
        .album
        .map(|a| album_name(s, a))
        .or(s.person.map(|p| person_name(s, p)));
    ui.global::<P>().set_inside(s.person.is_some());
    let pet = |id: i64| (s.people.iter()).any(|p| p.id == id && p.kind != Kind::Person);
    ui.global::<P>().set_inside_pet(s.person.is_some_and(pet));
    ui.set_in_album(albums::number(s));
    albums::tell(s, ui);
    ui.set_filter_name(album.map(|n| words::caps(&n).into()).unwrap_or_else(|| {
        s.filter
            .as_ref()
            .map(|(account, p)| {
                let name = p.trim_end_matches('/').rsplit('/').next();
                // (an account's top folder has no name of its own: the account's)
                name.filter(|n| !n.is_empty())
                    .or(s.names.get(account).map(String::as_str))
                    .unwrap_or("OneDrive")
                    .to_uppercase()
            })
            .unwrap_or_default()
            .into()
    }));
    let view_h = ui.get_win_height() - ui.get_grid_top();
    let range = layout::visible(&s.layout, s.scroll - AHEAD, s.scroll + view_h + AHEAD);
    likely_next(s, range.end);
    let mut tiles = Vec::with_capacity(range.len());
    let mut wanted = Vec::new();
    for t in &s.layout.tiles[range.clone()] {
        let it = &s.items[t.index];
        let img = s.images.get(&it.id).cloned();
        if img.is_none()
            && !s.asked.contains(&it.id)
            && let Some(root) = s.roots.get(&it.account)
        {
            wanted.push((it.id, root.join(&it.path)));
        }
        tiles.push(Tile {
            id: it.id as i32,
            x: t.x,
            y: t.y,
            w: t.w,
            h: t.h,
            loaded: img.is_some(),
            img: img.unwrap_or_default(),
            sel: s.selected.contains(&it.id),
            sync: i32::from(!it.online),
            hdr: it.hdr.is_some(),
            video: it.video,
            long: it.seconds.map(clock).unwrap_or_default().into(),
            heart: s.hearts.contains(&it.id),
            stars: s.marks.stars.get(&it.id).copied().unwrap_or(0).into(),
            moves: it.moves || s.live.contains_key(&it.id),
            n: stacked::count(s, it.id),
        });
    }
    if !wanted.is_empty() {
        let (q, cv) = &*s.queue;
        let mut q = q.lock().unwrap();
        // (the top of the screen last, so it comes off the stack first)
        for w in wanted.into_iter().rev() {
            s.asked.insert(w.0);
            q.push(w);
        }
        cv.notify_all();
    }
    ui.set_tiles(ModelRc::new(VecModel::from(tiles)));
    show_memories(s, ui);
    evict(s, view_h);

    let labels: Vec<Label> = s
        .layout
        .labels
        .iter()
        .filter(|l| l.y > s.scroll - AHEAD && l.y < s.scroll + view_h + AHEAD)
        .map(|l| {
            let first = &s.items[l.first];
            let day = day_key(first.when);
            let (mut p, mut v) = (0u64, 0u64);
            for it in s.items[l.first..]
                .iter()
                .take_while(|i| day_key(i.when) == day)
            {
                if it.video { v += 1 } else { p += 1 }
            }
            let d = local_time(first.when);
            let other_year = d.year() != Local::now().year();
            let text = words::caps(&words::day_named(&d, other_year));
            Label {
                x: 0.0,
                y: l.y,
                text: format!("{text} · {}", words::counted(p, v)).into(),
            }
        })
        .collect();
    ui.set_labels(ModelRc::new(VecModel::from(labels)));
    ui.set_content_height(s.layout.height + 140.0);
    ui.set_row_zoom((s.row / layout::TARGET * 100.0).round() as i32);

    // the heading and the ribbon's lens: the month at the top of the screen
    let top = s
        .layout
        .labels
        .iter()
        .take_while(|l| l.y <= s.scroll + 20.0)
        .last()
        .map(|l| l.first);
    let current = top
        .or(if s.items.is_empty() { None } else { Some(0) })
        .map(|i| month_key(s.items[i].when));
    match current.and_then(|k| s.months.iter().position(|m| m.0 == k)) {
        Some(mi) => {
            let (k, p, v, _) = s.months[mi];
            ui.set_month(words::month(k.rem_euclid(12) as u32).into());
            ui.set_year(k.div_euclid(12).to_string().into());
            // (searching: how many were found, not how many that month)
            let count = if s.query.is_empty() {
                tr!("{} THIS MONTH", words::counted(p, v))
            } else {
                tr!("{} FOUND", s.items.len())
            };
            let bottom = s.scroll + view_h;
            let about = on_screen(
                s.layout
                    .tiles
                    .iter()
                    .filter(|t| t.y + t.h > s.scroll && t.y < bottom)
                    .map(|t| &s.items[t.index])
                    .map(|i| (i.when, s.towns.get(&i.id).map(String::as_str))),
            );
            let subtitle = [about, count]
                .into_iter()
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            ui.set_subtitle(subtitle.into());
            ui.set_lens(month_short(k).into());
            ribbon::show(s, ui, mi);
        }
        None => {
            ui.set_month(tr!("Photos").into());
            ui.set_year("".into());
            ui.set_subtitle("".into());
            ui.set_lens("".into());
            ui.set_bars(ModelRc::new(VecModel::from(Vec::<Bar>::new())));
        }
    }

    if s.view == 0 && s.scale > 0 {
        let what = if s.scale == 2 {
            tr!("Years")
        } else {
            tr!("Months")
        };
        let (p, v) = s.months.iter().fold((0, 0), |a, m| (a.0 + m.1, a.1 + m.2));
        ui.set_month(what.into());
        ui.set_year("".into());
        ui.set_subtitle(words::counted(p, v).into());
        ribbon::show_stacks(s, ui);
    }

    let (title, text) = if s.roots.is_empty() {
        (
            tr!("Where are your photos?"),
            tr!(
                "In a folder on this computer, on OneDrive, or on your own Nextcloud. They stay where they are."
            ),
        )
    } else if !s.loaded {
        // (it's there in a moment: no words that come and go)
        (String::new(), String::new())
    } else if s.items.is_empty() && (s.scanning || crate::online::listing()) {
        (
            tr!("Looking for your photos…"),
            tr!("They appear here as they're found."),
        )
    } else if s.items.is_empty()
        && s.kind > 0
        && s.stars == 0
        && s.category == 0
        && s.only.is_none()
    {
        (
            if s.kind == 2 {
                tr!("No videos here")
            } else {
                tr!("No photos here")
            },
            tr!("Click “All” to see everything again."),
        )
    } else if s.items.is_empty() && !s.query.is_empty() {
        (
            tr!("Nothing found for “{}”", s.query),
            tr!("Try a place, part of a file or folder name, a month, a year or a camera."),
        )
    } else if s.items.is_empty()
        && (s.kind > 0 || s.stars > 0 || s.category > 0 || s.only.is_some())
    {
        (
            tr!("Nothing matches the filter"),
            tr!("Change the filter, or press ✕ beside it."),
        )
    } else if s.items.is_empty() && s.album == Some(0) {
        (
            tr!("No favourites yet"),
            tr!("Press F on a photo you love, or click its heart. They're kept together here."),
        )
    } else if s.items.is_empty() && s.person.is_some() {
        (
            tr!("No photos here"),
            tr!("The photos of this person aren't in the accounts and folders shown now."),
        )
    } else if s.items.is_empty() && s.album == Some(ON_PRIVATE) {
        (
            tr!("Nothing in the private place"),
            tr!("Right-click a photo and choose “Hide in the private place”."),
        )
    } else if s.items.is_empty() && s.album.is_some() {
        (
            tr!("This album is empty"),
            tr!("In Moments, pick photos and click “Album” in the bar that comes up."),
        )
    } else if s.items.is_empty() {
        (
            tr!("No photos found"),
            tr!("Photos and videos in the accounts and folders you chose in Options show here."),
        )
    } else {
        (String::new(), String::new())
    };
    ui.set_nothing_on(s.roots.is_empty());
    if s.roots.is_empty() {
        ui.set_pictures_there(crate::desktop::pictures().is_some());
        ui.set_onedrive_there(onedrive_waits(
            &crate::settings::load(),
            &crate::storage::accounts(),
        ));
    }
    ui.set_empty_title(title.into());
    ui.set_empty_text(text.into());

    let picked: Vec<&Item> = s
        .items
        .iter()
        .filter(|i| s.selected.contains(&i.id))
        .collect();
    let bytes: u64 = picked.iter().map(|i| i.size).sum();
    let hdr = picked.iter().filter(|i| i.hdr.is_some()).count();
    let mut info = how_big(bytes);
    if hdr > 0 {
        info.push_str(&format!(" · {hdr} HDR"));
    }
    ui.set_selected(picked.len() as i32);
    ui.set_selected_info(info.into());
}

/// Keeps memory flat in a big library: thumbnails far from the screen are let go (made again from
/// the disk cache, quickly, when scrolled back to).
fn evict(s: &mut State, view_h: f32) {
    const KEEP: usize = 800;
    if s.images.len() <= KEEP {
        return;
    }
    let near = layout::visible(&s.layout, s.scroll - 4.0 * view_h, s.scroll + 5.0 * view_h);
    let stacks = s.groups.iter().chain(&s.folders).chain(&s.shelves);
    let keep: HashSet<i64> = s.layout.tiles[near]
        .iter()
        .map(|t| s.items[t.index].id)
        // (the stacks' pictures too, or they'd be made again and again)
        .chain(stacks.flat_map(|f| f.samples.iter().copied()))
        .chain(s.bin_near.iter().copied())
        .chain(s.memories.iter().flat_map(|m| m.items.iter().copied()))
        // (and the film strip's, wherever the timeline is)
        .chain(
            s.viewing
                .into_iter()
                .flat_map(|i| i.saturating_sub(4)..(i + 5).min(s.items.len()))
                .map(|i| s.items[i].id),
        )
        .chain(
            s.people
                .iter()
                .filter(|p| s.faces.contains(&p.id) || s.faces_here.contains(&p.id))
                .map(Person::picture),
        )
        .collect();
    let mut keep: HashSet<i64> = keep.union(&s.copies.near).copied().collect();
    keep.extend(&s.tidy.near);
    keep.extend(&s.skies.near);
    // (thrown out while the map shows them, they'd come and go without end)
    if s.view == 5 {
        keep.extend(&s.atlas.near);
    }
    s.images.retain(|id, _| keep.contains(id));
    s.small.retain(|id, _| keep.contains(id));
    s.asked.retain(|id| keep.contains(id));
    let (q, _) = &*s.queue;
    q.lock().unwrap().retain(|(id, _)| keep.contains(id));
}

/// How a mouse wheel is being turned.
#[derive(Default)]
struct Wheel {
    last: Option<std::time::Instant>,
    up: bool,
    /// 1 for a slow turn, more the longer it's spun fast.
    pace: f32,
    /// Part of a month still to go, on the ribbon.
    rest: f32,
}

impl Wheel {
    /// One notch, as the window toolkit counts it.
    const NOTCH: f32 = 60.0;

    /// Notices a turn, and says how many notches it was.
    fn turn(&mut self, delta: f32, now: std::time::Instant) -> f32 {
        let notches = delta / Self::NOTCH;
        let fast = self
            .last
            .is_some_and(|l| now.duration_since(l) < std::time::Duration::from_millis(140));
        if fast && self.up == (delta > 0.0) {
            // (fine wheels send many small turns: together they count as much)
            self.pace = (self.pace * 1.2f32.powf(notches.abs())).min(12.0);
        } else {
            self.pace = 1.0;
            self.rest = 0.0;
        }
        self.last = Some(now);
        self.up = delta > 0.0;
        notches
    }

    /// How far to scroll. 0 for a touchpad, which the toolkit already moves with the fingers.
    fn pixels(&mut self, delta: f32, now: std::time::Instant, page: f32) -> f32 {
        // (wheels turn by whole notches, or by eighths of one)
        if delta == 0.0 || delta % (Self::NOTCH / 8.0) != 0.0 {
            return 0.0;
        }
        let notches = self.turn(delta, now);
        // (a screen and a half at most: any more is a jump, not scrolling)
        let most = page.max(300.0) * 1.5 * notches.abs().max(1.0);
        (notches * 150.0 * self.pace).clamp(-most, most)
    }

    /// How many months on, back when negative.
    fn months(&mut self, delta: f32, now: std::time::Instant) -> i32 {
        if delta == 0.0 {
            return 0;
        }
        let notches = self.turn(delta, now);
        let all = self.rest - notches * self.pace;
        self.rest = all.fract();
        all.trunc() as i32
    }
}

fn most_scroll(s: &State, ui: &PhotosWindow) -> f32 {
    (s.layout.height + 140.0 - (ui.get_win_height() - ui.get_grid_top())).max(0.0)
}

fn go_to(s: &mut State, ui: &PhotosWindow, top: f32) {
    ui.set_scroll_y(-top);
    s.scroll = top;
    show(s, ui);
}

/// "Dec 2026".
fn month_short(key: i32) -> String {
    words::short_month_year(key.rem_euclid(12) as u32, key.div_euclid(12))
}

thread_local! {
    /// What's under the panels, for their glass: the library's scene and the viewer's. Not in the
    /// state: the window asks for a pane while the state is in use.
    static SCENES: RefCell<[Option<(RgbaImage, f32)>; 2]> = const { RefCell::new([None, None]) };
}

/// `scale`: how many times smaller than the window it is.
fn put_scene(ui: &PhotosWindow, viewer: bool, scene: RgbaImage, scale: f32) {
    SCENES.with(|s| s.borrow_mut()[usize::from(viewer)] = Some((scene, scale)));
    let lens = ui.global::<Lens>();
    lens.set_version(lens.get_version().wrapping_add(1));
}

/// Finds out whether KDE's own blur could be used, and switches it on when glass was picked by hand
/// and nothing blurs (an add-on that stopped fitting after an update, for one). Glass that's only
/// there because it's the default never changes anyone's desktop.
fn look_for_blur(wanted: bool) {
    std::thread::spawn(move || {
        // (what the desktop already does is said a moment after the window opens)
        std::thread::sleep(std::time::Duration::from_millis(400));
        let possible = crate::desktop::blur_possible();
        let _ = slint::invoke_from_event_loop(move || {
            let switch = with(|s, ui| {
                s.blur_possible = possible;
                ui.set_glass_possible(possible);
                let works = s.blur.as_mut().is_some_and(|b| b.works());
                wanted
                    && possible
                    && !works
                    && s.ground == Background::Glass
                    && crate::settings::load().glass_picked
            });
            if switch != Some(true) {
                return;
            }
            std::thread::spawn(|| {
                if !crate::desktop::blur_on() {
                    return;
                }
                let _ = slint::invoke_from_event_loop(|| {
                    with(|s, ui| {
                        // (KDE's older way is only offered once the blur runs)
                        if s.blur.is_none() {
                            s.blur = crate::blur::Blur::new(ui.window());
                        }
                        ground(s, ui);
                        backdrop_now(s, ui);
                    });
                });
            });
        });
    });
}

/// Shows the background that was picked: glass only when the desktop blurs, else the photos' own light.
fn ground(s: &mut State, ui: &PhotosWindow) {
    let can = s.blur.as_mut().is_some_and(|b| b.works());
    let glass = s.ground == Background::Glass && can;
    ui.set_glass_can(can);
    if let Some(b) = &s.blur {
        b.set(glass);
    }
    ui.global::<Lens>().set_on(glass);
    ui.set_ground(match s.ground {
        Background::Glass if can => 0,
        Background::Dark => 2,
        _ => 1,
    });
    ui.window().request_redraw();
}

thread_local!(static LAST: RefCell<Option<Drawn>> = const { RefCell::new(None) });

/// How long new light takes to fade in (as in the window's own animation, and a little over).
const GLOW_FADE: std::time::Duration = std::time::Duration::from_millis(330);

/// Draws the backdrop even when nothing moved (the background was switched).
fn backdrop_now(s: &mut State, ui: &PhotosWindow) {
    LAST.with(|l| *l.borrow_mut() = None);
    backdrop(s, ui);
}

/// What a strip was last drawn from, to know when it has to be drawn again.
#[derive(Clone, Copy, PartialEq)]
struct Drawn {
    scroll: f32,
    small: usize,
    /// The window's size, the timeline's length and the background: any change, and it's another scene.
    of: (f32, f32, f32, i32),
    at: std::time::Instant,
}

/// The glow four times bigger, dimmed so the photos stand out, and with a grain too fine to see:
/// without it, light this soft shows as steps.
fn smooth(small: &RgbaImage) -> RgbaImage {
    let (w, h) = (small.width() * 4, small.height() * 4);
    let mut out = imageops::resize(small, w, h, imageops::FilterType::Triangle);
    let mut seed = 0x9e37_79b9u32;
    for p in out.pixels_mut() {
        // (xorshift: any even noise will do)
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let grain = (seed >> 24) as f32 / 256.0;
        for c in &mut p.0[..3] {
            *c = (f32::from(*c) * 0.6 + grain) as u8;
        }
    }
    out
}

/// The photos on screen and a screen either side, small: what the scene behind is drawn from.
struct Strip {
    size: (f32, f32),
    top: f32,
    pieces: Vec<(Arc<RgbaImage>, f32, f32, f32, f32)>,
}

impl Strip {
    fn of(s: &State, ui: &PhotosWindow) -> Self {
        let size = (ui.get_win_width(), ui.get_win_height());
        let (gx, gy) = (ui.get_grid_x(), ui.get_grid_top());
        let top = s.scroll - size.1;
        let seen = layout::visible(&s.layout, top - gy, top + 3.0 * size.1);
        let pieces = s.layout.tiles[seen]
            .iter()
            .filter_map(|t| {
                let small = s.small.get(&s.items[t.index].id)?.clone();
                Some((small, gx + t.x, gy + t.y - top, t.w, t.h))
            })
            .collect();
        Strip { size, top, pieces }
    }

    /// `scale` times smaller, on `base`.
    fn draw(&self, scale: f32, base: [u8; 4]) -> RgbaImage {
        let size = |v: f32| ((v / scale).ceil() as u32).max(8);
        let (w, h) = (size(self.size.0), size(3.0 * self.size.1));
        let mut scene = RgbaImage::from_pixel(w, h, image::Rgba(base));
        for (small, x, y, w, h) in &self.pieces {
            let side = |v: f32| ((v / scale).round() as u32).max(1);
            let piece =
                imageops::resize(&**small, side(*w), side(*h), imageops::FilterType::Triangle);
            let at = |v: f32| (v / scale).round() as i64;
            imageops::overlay(&mut scene, &piece, at(*x), at(*y));
        }
        scene
    }
}

/// The page on screen (from under the heading to the window's foot), blurred and see-through between
/// the photos: what a page turns into while it slides to the next (app.slint, `turn`).
fn soft_page(s: &State, ui: &PhotosWindow) -> RgbaImage {
    const SCALE: f32 = 4.0;
    let (gx, top) = (ui.get_grid_x(), ui.get_grid_top());
    let (w, h) = (ui.get_win_width(), (ui.get_win_height() - top).max(1.0));
    let size = |v: f32| ((v / SCALE).ceil() as u32).max(8);
    let mut page = RgbaImage::new(size(w), size(h));
    let mut put = |picture: &RgbaImage, x: f32, y: f32, w: f32, h: f32| {
        let side = |v: f32| ((v / SCALE).round() as u32).max(1);
        let piece = cover(picture, side(w), side(h));
        let at = |v: f32| (v / SCALE).round() as i64;
        imageops::overlay(&mut page, &piece, at(x), at(y));
    };
    if timeline_shows(s) {
        for t in &s.layout.tiles[layout::visible(&s.layout, s.scroll, s.scroll + h)] {
            if let Some(small) = s.small.get(&s.items[t.index].id) {
                put(small, gx + t.x, t.y - s.scroll, t.w, t.h);
            }
        }
    }
    if s.view != 0 || s.scale != 0 {
        // (as the stacks are laid out in app.slint)
        let mixed = folder_page(s).is_some();
        let people = s.view == 3;
        let (each_w, each_h) = if people {
            (176.0, 212.0)
        } else {
            (296.0, 280.0)
        };
        let (dx, dy, pw, ph) = if people {
            (14.0, 4.0, 132.0, 132.0)
        } else {
            (0.0, 16.0, 272.0, 176.0)
        };
        let cols = if mixed {
            beside(s.width)
        } else {
            ui.get_stacks_cols().max(1) as usize
        };
        for (i, f) in slint::Model::iter(&ui.get_folders()).enumerate() {
            let at = if mixed { -s.scroll } else { ui.get_stacks_y() };
            let y = 20.0 + at + (i / cols) as f32 * each_h + dy;
            if y > h {
                break;
            }
            if y + ph < 0.0 {
                continue;
            }
            if let Some(p) = f.a.to_rgba8()
                && p.width() > 0
                && let Some(p) = RgbaImage::from_raw(p.width(), p.height(), p.as_bytes().to_vec())
            {
                put(&p, gx + (i % cols) as f32 * each_w + dx, y, pw, ph);
            }
        }
    }
    imageops::fast_blur(&page, 3.0)
}

/// The middle of a picture, `w` by `h`: filled, nothing stretched.
fn cover(p: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let k = (p.width() as f32 / w as f32).min(p.height() as f32 / h as f32);
    let cut = |v: u32, of: u32| ((v as f32 * k).round() as u32).clamp(1, of);
    let (cw, ch) = (cut(w, p.width()), cut(h, p.height()));
    let (x, y) = ((p.width() - cw) / 2, (p.height() - ch) / 2);
    let piece = imageops::crop_imm(p, x, y, cw, ch).to_image();
    imageops::thumbnail(&piece, w, h)
}

/// The scene behind the panels and the glow. It's a strip three screens tall that moves with the
/// photos, so scrolling needs no drawing; a new one is drawn before its end comes near, and when
/// pictures have arrived (not too often: their light fades in). Drawn on a thread of its own, one at
/// a time.
fn backdrop(s: &mut State, ui: &PhotosWindow) {
    let h = ui.get_win_height();
    let ground = ui.get_ground();
    let now = Drawn {
        scroll: s.scroll,
        small: s.small.len(),
        of: (ui.get_win_width(), h, s.layout.height, ground),
        at: std::time::Instant::now(),
    };
    let last = LAST.with(|l| *l.borrow());
    let same = last.filter(|l| l.of == now.of);
    if let Some(l) = same {
        let moved = (now.scroll - l.scroll).abs();
        let since = now.at.duration_since(l.at);
        if moved < h * 0.4 && (l.small == now.small || since < GLOW_FADE) {
            return;
        }
    }
    if DRAWING.swap(true, Ordering::AcqRel) {
        return;
    }
    LAST.with(|l| *l.borrow_mut() = Some(now));
    // (far from the last one, or something else altogether: nothing to fade from)
    let near = same.is_some_and(|l| (now.scroll - l.scroll).abs() < h * 1.5);
    let from = Strip::of(s, ui);
    std::thread::spawn(move || {
        const DARK: [u8; 4] = [11, 12, 14, 255];
        // (glass: clear where there's no photo, so what the desktop blurs shows there too; a light
        // frost, as the lens at the edge needs something left to bend)
        let made = carefully(|| {
            let (scene, glow) = match ground {
                0 => (imageops::fast_blur(&from.draw(4.0, [0; 4]), 2.2), None),
                _ => (
                    imageops::fast_blur(&from.draw(8.0, DARK), 3.5),
                    (ground == 1).then(|| {
                        pixels(&smooth(&imageops::fast_blur(&from.draw(16.0, DARK), 4.4)))
                    }),
                ),
            };
            let flat = pixels(&scene);
            (scene, glow, flat)
        });
        let top = from.top;
        let _ = slint::invoke_from_event_loop(move || {
            DRAWING.store(false, Ordering::Release);
            let Ok((scene, glow, flat)) = made else {
                return;
            };
            with(|_, ui| {
                // (switched meanwhile: another one is on its way)
                if ui.get_ground() != ground {
                    return;
                }
                ui.set_strip_top(top);
                if ground == 0 {
                    return put_scene(ui, false, scene, 4.0);
                }
                ui.set_backdrop(Image::from_rgba8(flat));
                let Some(glow) = glow else { return };
                // two layers, taking turns: the new light fades in over the old
                let front = !ui.get_glow_front();
                if front || !near {
                    ui.set_glow_b(Image::from_rgba8(glow.clone()));
                    ui.set_glow_b_top(top);
                }
                if !front || !near {
                    ui.set_glow_a(Image::from_rgba8(glow));
                    ui.set_glow_a_top(top);
                }
                ui.set_glow_front(front);
            });
        });
    });
}

/// A scene is being drawn.
static DRAWING: AtomicBool = AtomicBool::new(false);

/// What a worker found for a tile.
enum Preview {
    Here(RgbaImage),
    Online(Far),
    /// It's on its way.
    #[cfg(windows)]
    Soon,
    /// It couldn't be had just now.
    Later,
    /// It can't be read.
    Never,
}

fn preview_of(th: &Thumbnailer, id: i64, path: &std::path::Path) -> Preview {
    if id < people::FACES {
        // (cut from a photo, which may be online)
        return people::cover(id, path).map_or(Preview::Later, Preview::Here);
    }
    if !path.exists() {
        // (its drive isn't there: it may be in a moment)
        return crate::online::far(path).map_or(Preview::Later, Preview::Online);
    }
    let small = thumbs::large(th, path).and_then(|p| image::open(p).ok());
    match small {
        Some(i) => Preview::Here(i.to_rgba8()),
        // (it has one once it's here)
        None if files::is_online_only(path) => preview_online_only(path),
        None => Preview::Never,
    }
}

/// Of a file that's in its folder but only online. In one that Nextcloud's own app keeps, the server has a picture of
/// it; for others Windows is asked. The file itself isn't read.
fn preview_online_only(path: &std::path::Path) -> Preview {
    if let Some(far) = crate::online::listed(path) {
        return Preview::Online(far);
    }
    #[cfg(windows)]
    {
        use crate::engine::only_online::{Picture, picture};
        match picture(path, 512) {
            Picture::Is(i) => return Preview::Here(i),
            Picture::Soon => return Preview::Soon,
            Picture::None => {}
        }
    }
    Preview::Later
}

fn start_workers(queue: &Queue) {
    let n = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 6);
    for _ in 0..n {
        let queue = queue.clone();
        std::thread::spawn(move || {
            let th = Thumbnailer::build(&thumbs::cache_dir());
            loop {
                let (id, path) = {
                    let (q, cv) = &*queue;
                    let mut q = q.lock().unwrap();
                    loop {
                        if let Some(job) = q.pop() {
                            break job;
                        }
                        q = cv.wait(q).unwrap();
                    }
                };
                match preview_of(&th, id, &path) {
                    Preview::Here(img) => preview_ready(id, img),
                    // (fetched by others: slow ones don't keep what's here waiting)
                    Preview::Online(far) => crate::online::want(id, far),
                    Preview::Later => preview_later(id, std::time::Duration::from_secs(20)),
                    #[cfg(windows)]
                    Preview::Soon => preview_later(id, std::time::Duration::from_secs(3)),
                    Preview::Never => {}
                }
            }
        });
    }
    crate::online::fetch_previews(crate::online::Told {
        ready: preview_fetched,
        later: preview_later,
    });
}

/// The next few screens' previews are fetched before they're scrolled to, when nothing else is.
fn likely_next(s: &State, end: usize) {
    thread_local!(static AT: RefCell<(usize, usize)> = const { RefCell::new((usize::MAX, 0)) });
    let now = (end / 24, s.items.len());
    if AT.replace(now) == now {
        return;
    }
    let next: Vec<PathBuf> = s
        .layout
        .tiles
        .iter()
        .skip(end)
        .take(240)
        .filter_map(|t| s.items.get(t.index))
        .filter(|i| i.online && !s.images.contains_key(&i.id))
        .filter_map(|i| Some(s.roots.get(&i.account)?.join(&i.path)))
        .collect();
    crate::online::soon(next);
}

/// A preview that was fetched is there.
fn preview_fetched(id: i64, file: &std::path::Path) {
    let Ok(img) = image::open(file) else {
        let _ = std::fs::remove_file(file);
        return;
    };
    // (as big as those of the photos that are here)
    let img = if img.width().max(img.height()) > 512 {
        img.thumbnail(512, 512)
    } else {
        img
    };
    preview_ready(id, img.to_rgba8());
}

/// It isn't there yet: tried again when it's looked at after a while.
fn preview_later(id: i64, wait: std::time::Duration) {
    let _ = slint::invoke_from_event_loop(move || {
        slint::Timer::single_shot(wait, move || {
            with(|s, ui| {
                s.asked.remove(&id);
                refresh_soon(s, ui);
            });
        });
    });
}

fn preview_ready(id: i64, img: RgbaImage) {
    let small = imageops::thumbnail(&img, SMALL, SMALL);
    let buf = pixels(&img);
    let _ = slint::invoke_from_event_loop(move || {
        with(|s, ui| {
            s.images.insert(id, Image::from_rgba8(buf));
            s.small.insert(id, Arc::new(small));
            refresh_soon(s, ui);
        });
    });
}

/// The film strip under the opened photo: the four either side of it.
fn show_strip(s: &mut State, ui: &PhotosWindow) {
    let Some(i) = s.viewing else { return };
    let mut strip = Vec::new();
    let mut wanted = Vec::new();
    for k in i as i64 - 4..=i as i64 + 4 {
        let Some(n) = usize::try_from(k).ok().filter(|n| *n < s.items.len()) else {
            strip.push(Image::default());
            continue;
        };
        let other = &s.items[n];
        strip.push(s.images.get(&other.id).cloned().unwrap_or_default());
        if !s.images.contains_key(&other.id)
            && !s.asked.contains(&other.id)
            && let Some(root) = s.roots.get(&other.account)
        {
            wanted.push((other.id, root.join(&other.path)));
        }
    }
    ui.set_strip(ModelRc::new(VecModel::from(strip)));
    ui.set_strip_current(4);
    if !wanted.is_empty() {
        let (q, cv) = &*s.queue;
        let mut q = q.lock().unwrap();
        for w in wanted {
            s.asked.insert(w.0);
            q.push(w);
        }
        cv.notify_all();
    }
}

/// Many thumbnails arrive at once: the screen is redrawn once per frame, not once per picture.
fn refresh_soon(_s: &mut State, _ui: &PhotosWindow) {
    thread_local!(static PENDING: RefCell<bool> = const { RefCell::new(false) });
    if PENDING.with(|p| p.replace(true)) {
        return;
    }
    slint::Timer::single_shot(std::time::Duration::from_millis(16), || {
        PENDING.with(|p| *p.borrow_mut() = false);
        with(|s, ui| {
            show(s, ui);
            show_strip(s, ui);
            if s.faces_wait
                && let Some(id) = s.viewing.and_then(|i| s.items.get(i)).map(|i| i.id)
            {
                show_faces_here(s, ui, id);
            }
            copies_page::pictures(s, ui);
            tidy::show(s, ui);
            sky_page::pictures(s, ui);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_whose_drive_is_away_is_asked_for_again() {
        let dir = tempfile::tempdir().unwrap();
        let th = Thumbnailer::build(&dir.path().join("thumbnails"));
        let file = dir.path().join("Stick/a.png");
        let of = || preview_of(&th, 1, &file);
        assert!(matches!(of(), Preview::Later));
        std::fs::create_dir(dir.path().join("Stick")).unwrap();
        RgbaImage::new(40, 30).save(&file).unwrap();
        assert!(matches!(of(), Preview::Here(_)));
        // (one that can't be read is no use asking for)
        std::fs::write(&file, "not a picture").unwrap();
        assert!(matches!(of(), Preview::Never));
    }

    #[test]
    fn a_folders_own_photos_start_under_its_subfolders() {
        assert_eq!(room_for(0, 1520.0), 20.0);
        assert_eq!((room_for(1, 1520.0), room_for(5, 1520.0)), (348.0, 348.0));
        assert_eq!(room_for(6, 1520.0), 628.0);
        assert_eq!(room_for(2, 100.0), 628.0, "a narrow window: one beside");
        assert_eq!((beside(1130.0), beside(1240.0)), (3, 4));
    }

    #[test]
    fn enter_takes_the_one_that_was_typed() {
        let mut v: Vec<slint::SharedString> = ["Old Trips", "trips", "Trips", "Trips 2"]
            .map(Into::into)
            .into();
        very_one_first(&mut v, " Trips ");
        assert_eq!(v, ["Trips", "trips", "Old Trips", "Trips 2"]);
    }

    #[test]
    fn the_wheel_goes_further_the_faster_it_is_spun() {
        let start = std::time::Instant::now();
        let at = |ms| start + std::time::Duration::from_millis(ms);
        let mut w = Wheel::default();
        assert_eq!(w.pixels(-60.0, at(0), 900.0), -150.0);
        assert_eq!(w.pixels(-60.0, at(500), 900.0), -150.0, "slowly: the same");
        let far: f32 = (0..30)
            .map(|i| w.pixels(-60.0, at(550 + i * 40), 900.0))
            .sum();
        assert!(far < -25_000.0, "{far}");
        assert_eq!(
            w.pixels(-60.0, at(1750), 900.0),
            -1350.0,
            "but no more than this"
        );
        assert_eq!(
            w.pixels(60.0, at(1760), 900.0),
            150.0,
            "turned round: slow again"
        );
        assert_eq!(w.pixels(-3.3, at(1770), 900.0), 0.0, "a touchpad");
    }

    #[test]
    fn months_and_years_stack_up() {
        let item = |id, video| Item {
            id,
            video,
            ..Item::default()
        };
        let items: Vec<Item> = (0..7).map(|i| item(i, i == 0)).collect();
        let dec = 2026 * 12 + 11;
        let months = [(dec, 4, 1, 0), (dec - 1, 1, 0, 5), (dec - 12, 1, 0, 6)];
        let m = groups(&months, &items, false);
        let names: Vec<&str> = m.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["December 2026", "November 2026", "December 2025"]);
        assert_eq!(m[0].samples, [0, 1, 2], "videos have pictures too");
        let y = groups(&months, &items, true);
        assert_eq!((y.len(), y[0].name.as_str()), (2, "2026"));
        assert_eq!((y[0].photos, y[0].videos), (5, 1));
        assert_eq!(y[0].samples, [0, 5], "from different months");
        assert!(groups(&[], &[], true).is_empty());
    }

    #[test]
    fn the_heading_says_where_and_when() {
        let at = |y, m, d| {
            Local
                .with_ymd_and_hms(y, m, d, 12, 0, 0)
                .unwrap()
                .timestamp()
        };
        let of = |v: &[(i64, Option<&'static str>)]| on_screen(v.iter().copied());
        let (c, k) = (Some("Seattle"), Some("Tacoma"));
        assert_eq!(
            of(&[
                (at(2026, 12, 15), k),
                (at(2026, 12, 13), c),
                (at(2026, 12, 12), c)
            ]),
            "SEATTLE, TACOMA · 12–15 DEC 2026"
        );
        assert_eq!(of(&[(at(2026, 12, 15), None)]), "15 DEC 2026");
        assert_eq!(
            of(&[(at(2026, 1, 2), None), (at(2025, 12, 30), None)]),
            "30 DEC 2025 – 2 JAN 2026"
        );
        assert_eq!(
            of(&[(at(2026, 2, 2), None), (at(2026, 1, 30), None)]),
            "30 JAN – 2 FEB 2026"
        );
        let many = ["A", "B", "C", "D", "E"].map(|t| (at(2026, 1, 1), Some(t)));
        assert_eq!(on_screen(many.into_iter()), "A, B, C + 2 MORE · 1 JAN 2026");
        assert_eq!(of(&[]), "");
    }

    #[test]
    fn a_change_that_trips_up_is_said_and_never_waited_for() {
        let before = WORKING.load(Ordering::Acquire);
        let working = Working::new();
        let made = carefully(|| {
            let _w = working;
            if before < u64::MAX {
                panic!("a damaged file");
            }
        });
        assert!(made.is_err());
        assert_eq!(WORKING.load(Ordering::Acquire), before);
        assert_eq!(carefully(|| 5), Ok(5));
    }

    #[test]
    fn changes_wait_for_their_turn() {
        let (say, said) = std::sync::mpsc::channel();
        let turns: Vec<Turn> = (0..5).map(|_| Turn::take()).collect();
        // (the last ones are ready first)
        for (n, t) in turns.into_iter().enumerate().rev() {
            let say = say.clone();
            std::thread::spawn(move || {
                if n == 2 {
                    // (one that goes wrong doesn't hold the others up)
                    return drop(t);
                }
                t.wait();
                say.send(n).unwrap();
            });
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        drop(say);
        assert_eq!(said.iter().collect::<Vec<_>>(), [0, 1, 3, 4]);
    }

    #[test]
    fn folders_come_with_the_ones_above() {
        let f = folders_of(["b/c/d/1.jpg", "b/c/2.jpg", "A/3.jpg", "4.jpg"].into_iter());
        assert_eq!(f, ["", "A", "b", "b/c", "b/c/d"]);
    }

    #[test]
    fn zooming_keeps_the_photo_under_the_mouse() {
        let ratios = vec![1.5; 200];
        let days: Vec<i64> = (0..200).map(|i| i / 23).collect();
        let at = |row| layout::justify(&ratios, &days, 1200.0, row);
        let (old, new) = (at(196.0), at(300.0));
        for i in [0, 40, 150] {
            let (a, b) = (old.tiles[i], new.tiles[i]);
            // (the first of that row is what's followed)
            let first = old.tiles.iter().position(|t| t.y == a.y).unwrap();
            let b = if first == i { b } else { new.tiles[first] };
            let y = follow(&old, &new, a.y + a.h / 2.0);
            assert!((y - (b.y + b.h / 2.0)).abs() < 1.0);
        }
        assert_eq!(follow(&old, &new, 1e9), 1e9, "past the end");
        assert_eq!(row_height(f32::NAN), layout::TARGET);
        assert_eq!(row_height(9000.0), 560.0);
    }

    #[test]
    fn shift_picks_what_is_between() {
        let lib = Library::in_memory().unwrap();
        for k in 0..5 {
            let m = crate::engine::metadata::Metadata::default();
            lib.put("a", &format!("{k}.jpg"), false, 1, 100 - k, None, &m, 1)
                .unwrap();
        }
        let items = lib.timeline().unwrap();
        let id: Vec<i64> = items.iter().map(|i| i.id).collect();
        assert_eq!(between(&items, id[1], id[3]), id[1..=3]);
        assert_eq!(between(&items, id[3], id[1]), id[1..=3], "upwards too");
        assert_eq!(between(&items, id[2], id[2]), [id[2]]);
        assert_eq!(between(&items, -1, id[2]), [id[2]], "the start is gone");
        assert!(between(&items, id[1], -1).is_empty());
    }

    #[test]
    fn every_spot_gets_its_names_once() {
        let f = std::env::temp_dir().join(format!("ddp-spots-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&f);
        let lib = Library::open(&f).unwrap();
        for (name, lat, lon) in [
            ("a.jpg", 47.6209, -122.2321),
            ("b.jpg", 47.6210, -122.2322),
            ("sea.jpg", -40.0, -120.0),
        ] {
            let m = crate::engine::metadata::Metadata {
                latitude: Some(lat),
                longitude: Some(lon),
                ..Default::default()
            };
            lib.put("acc", name, false, 1, 1, None, &m, 1).unwrap();
        }
        assert_eq!(name_places_now(&f), Some(2), "two photos share a spot");
        assert_eq!(name_places_now(&f), Some(0), "nothing left, the sea too");
        let n = lib.spot(crate::places::spot(47.6209, -122.2321)).unwrap();
        assert!(n.unwrap().words.contains("Seattle"));
        drop(lib);
        for end in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{end}", f.display()));
        }
    }

    #[test]
    fn the_folder_a_file_is_in() {
        assert_eq!(folder_of("Trips/North/a.jpg"), "Trips/North/");
        assert_eq!(folder_of("a.jpg"), "");
    }
}
