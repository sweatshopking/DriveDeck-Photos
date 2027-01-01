// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Videos through mpv's library, which plays about every format there is, on the graphics card
//! where it can, and tones HDR for this screen. It's looked for when a video is first needed:
//! without it everything else still works.

use drivedeck_core::tr;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::tried::Notes;
use image::RgbaImage;

use super::hevc::Why;

/// What to say when it isn't there.
pub fn missing() -> String {
    tr!("This video can't be played yet: your system is missing mpv, a free player.")
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Param {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct RawEvent {
    id: c_int,
    error: c_int,
    about: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct RawEnd {
    reason: c_int,
    error: c_int,
}

#[cfg(windows)]
#[repr(C)]
struct RawLine {
    from: *const c_char,
    level: *const c_char,
    text: *const c_char,
}

#[repr(C)]
struct GlInit {
    address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    with: *mut c_void,
}

#[repr(C)]
struct Fbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    format: c_int,
}

type Handle = *mut c_void;

/// The functions of the library that are used here (its interface 2, stable since 2022).
struct Lib {
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    destroy: unsafe extern "C" fn(Handle),
    option: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    command: unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int,
    set: unsafe extern "C" fn(Handle, u64, *const c_char, c_int, *mut c_void) -> c_int,
    observe: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    wait: unsafe extern "C" fn(Handle, f64) -> *mut RawEvent,
    wakeup: unsafe extern "C" fn(Handle),
    #[cfg(windows)]
    log: unsafe extern "C" fn(Handle, *const c_char) -> c_int,
    r_create: unsafe extern "C" fn(*mut Handle, Handle, *mut Param) -> c_int,
    r_callback:
        unsafe extern "C" fn(Handle, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void),
    r_update: unsafe extern "C" fn(Handle) -> u64,
    r_render: unsafe extern "C" fn(Handle, *mut Param) -> c_int,
    r_free: unsafe extern "C" fn(Handle),
    _lib: libloading::Library,
}

fn lib() -> Option<&'static Lib> {
    static LIB: Mutex<Option<&'static Lib>> = Mutex::new(None);
    let mut l = LIB.lock().unwrap_or_else(|e| e.into_inner());
    // (not there: looked for again next time, it may have been installed since)
    if l.is_none() {
        *l = find().map(|l| &*Box::leak(Box::new(l)));
    }
    *l
}

fn find() -> Option<Lib> {
    // SAFETY: mpv's own library, with the names and shapes of its documented interface 2.
    unsafe {
        // (it reads numbers the C way, whatever the language)
        libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr());
        // (1: Ubuntu 22.04's and Debian 11's; what's used here is the same in both)
        let names = ["libmpv.so.2", "libmpv.so.1"].map(String::from);
        let l = super::lib_file::open(&names, "libmpv-2.dll")?;
        macro_rules! get {
            ($n:literal) => {
                *l.get(concat!($n, "\0").as_bytes()).ok()?
            };
        }
        Some(Lib {
            create: get!("mpv_create"),
            initialize: get!("mpv_initialize"),
            destroy: get!("mpv_terminate_destroy"),
            option: get!("mpv_set_option_string"),
            command: get!("mpv_command_async"),
            set: get!("mpv_set_property_async"),
            observe: get!("mpv_observe_property"),
            wait: get!("mpv_wait_event"),
            wakeup: get!("mpv_wakeup"),
            #[cfg(windows)]
            log: get!("mpv_request_log_messages"),
            r_create: get!("mpv_render_context_create"),
            r_callback: get!("mpv_render_context_set_update_callback"),
            r_update: get!("mpv_render_context_update"),
            r_render: get!("mpv_render_context_render"),
            r_free: get!("mpv_render_context_free"),
            _lib: l,
        })
    }
}

pub fn there() -> bool {
    lib().is_some()
}

/// What a video tells while it plays.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    At(f64),
    Length(f64),
    Paused(bool),
    Ended(bool),
    /// As it's shown, and how far (in degrees, to the right) it's turned for that.
    Size(u32, u32, u32),
    /// Its light goes above white.
    Hdr(bool),
    /// How bright its brightest is, as the file says: how many times white.
    Peak(f64),
    Failed,
    /// What Windows made of a video in HEVC, when it isn't a picture. (It goes on by itself, maybe with only the sound.)
    Hevc(Why),
}

/// One player.
pub struct Mpv {
    lib: &'static Lib,
    handle: Handle,
}

// SAFETY: mpv's functions may be called from any thread, at the same time too.
unsafe impl Send for Mpv {}
unsafe impl Sync for Mpv {}

impl Drop for Mpv {
    fn drop(&mut self) {
        // SAFETY: the one handle, not used after; pictures of it (`Picture`) hold it alive.
        unsafe { (self.lib.destroy)(self.handle) }
    }
}

fn is_address(file: &str) -> bool {
    // (an open line only for one's own server that has no other: that was said when it was connected)
    file.starts_with("https://") || file.starts_with("http://")
}

impl Mpv {
    pub fn new(options: &[(&str, &str)]) -> Option<Arc<Mpv>> {
        let lib = lib()?;
        // SAFETY: as documented: made, options, then started.
        unsafe {
            let handle = (lib.create)();
            if handle.is_null() {
                return None;
            }
            let m = Mpv { lib, handle };
            // (only the file it's given: no settings of mpv's, no scripts, nothing from the net)
            for (k, v) in [
                ("config", "no"),
                ("load-scripts", "no"),
                ("ytdl", "no"),
                ("access-references", "no"),
                ("autoload-files", "no"),
                ("osc", "no"),
                ("osd-level", "0"),
                ("input-default-bindings", "no"),
                ("input-vo-keyboard", "no"),
                ("terminal", "no"),
                ("vo", "libmpv"),
                ("keep-open", "yes"),
                ("idle", "yes"),
            ]
            .iter()
            .chain(options)
            {
                let (k, v) = (CString::new(*k).ok()?, CString::new(*v).ok()?);
                // (an older mpv may not know one: the rest still counts)
                (lib.option)(handle, k.as_ptr(), v.as_ptr());
            }
            if (lib.initialize)(handle) < 0 {
                return None;
            }
            // (why Windows didn't open one is only said there: `Event::Hevc`)
            #[cfg(windows)]
            (lib.log)(handle, c"error".as_ptr());
            // (once, for the log: when a video goes wrong, it depends on these)
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                let of = |n| m.text(n).unwrap_or_default();
                crate::note!(
                    "videos: {}, FFmpeg {}",
                    of(c"mpv-version"),
                    of(c"ffmpeg-version")
                );
            });
            Some(Arc::new(m))
        }
    }

    /// What mpv says of itself or the video.
    fn text(&self, name: &CStr) -> Option<String> {
        type Get = unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char;
        type Free = unsafe extern "C" fn(*mut c_void);
        // SAFETY: documented functions of the same library; what the one gives is let go by the other
        unsafe {
            let get = self
                .lib
                ._lib
                .get::<Get>(b"mpv_get_property_string\0")
                .ok()?;
            let free = self.lib._lib.get::<Free>(b"mpv_free\0").ok()?;
            let s = get(self.handle, name.as_ptr());
            if s.is_null() {
                return None;
            }
            let text = CStr::from_ptr(s).to_string_lossy().into_owned();
            free(s.cast());
            Some(text)
        }
    }

    pub fn command(&self, args: &[&str]) {
        let args: Vec<CString> = args.iter().filter_map(|a| CString::new(*a).ok()).collect();
        self.run(&args);
    }

    fn run(&self, args: &[CString]) {
        let mut p: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        p.push(std::ptr::null());
        // SAFETY: a list ended by null; mpv copies it.
        unsafe { (self.lib.command)(self.handle, 0, p.as_ptr()) };
    }

    pub fn play(&self, file: &Path) {
        // (an address of a video that's only online: only ever from `online::stream`)
        if let Some(url) = file.to_str().filter(|f| is_address(f)) {
            if let (Ok(load), Ok(url)) = (CString::new("loadfile"), CString::new(url)) {
                self.run(&[load, url]);
            }
            return;
        }
        // (a whole path, from its "/": it's never taken for an address or an option)
        let path = std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf());
        if let (Ok(load), Some(f)) = (CString::new("loadfile"), super::c_path(&path)) {
            self.run(&[load, f]);
        }
    }

    pub fn set_flag(&self, name: &CStr, on: bool) {
        let mut v = c_int::from(on);
        // SAFETY: format 3 is a flag; mpv copies it.
        unsafe { (self.lib.set)(self.handle, 0, name.as_ptr(), 3, (&raw mut v).cast()) };
    }

    pub fn set_number(&self, name: &CStr, mut v: f64) {
        // SAFETY: format 5 is a double; mpv copies it.
        unsafe { (self.lib.set)(self.handle, 0, name.as_ptr(), 5, (&raw mut v).cast()) };
    }

    /// Tells what happens, until `stop`. On a thread of its own.
    pub fn listen(
        self: &Arc<Self>,
        stop: Arc<std::sync::atomic::AtomicBool>,
        tell: impl Fn(Event),
    ) {
        let watched: [(&CStr, c_int); 9] = [
            (c"time-pos", 5),
            (c"duration", 5),
            (c"pause", 3),
            (c"eof-reached", 3),
            (c"dwidth", 4),
            (c"dheight", 4),
            // (as the file says it: also where mpv is told to leave it, in memory)
            (c"video-dec-params/rotate", 4),
            (c"video-params/gamma", 1),
            (c"video-params/sig-peak", 5),
        ];
        for (i, (name, format)) in watched.iter().enumerate() {
            // SAFETY: a name that lives on, and a documented format.
            unsafe { (self.lib.observe)(self.handle, i as u64 + 1, name.as_ptr(), *format) };
        }
        let mut size = (0u32, 0u32, 0u32);
        while !stop.load(std::sync::atomic::Ordering::Acquire) {
            // SAFETY: only this thread waits; what it points to is good until the next wait.
            let e = unsafe { &*(self.lib.wait)(self.handle, 0.5) };
            match e.id {
                1 => return,
                #[cfg(windows)]
                2 => {
                    // SAFETY: this event comes with this; its text ends in a zero.
                    let (from, line) = unsafe {
                        let l = &*e.data.cast::<RawLine>();
                        let text = |t| CStr::from_ptr(t).to_string_lossy();
                        (text(l.from), text(l.text))
                    };
                    // (FFmpeg's own lines all go to the first player there is, also those about another one's video)
                    if !from.starts_with("ffmpeg")
                        && let Some(why) = super::hevc::of(&line)
                    {
                        tell(Event::Hevc(why));
                    }
                }
                // the end of the file: 4 = by an error
                7 => {
                    // SAFETY: this event comes with this.
                    if !e.data.is_null() && unsafe { &*e.data.cast::<RawEnd>() }.reason == 4 {
                        tell(Event::Failed);
                    }
                }
                22 => {
                    // SAFETY: this event comes with this; the format says what's in it.
                    let (number, flag, whole) = unsafe {
                        let p = &*e.data.cast::<RawProperty>();
                        if p.data.is_null() {
                            continue;
                        }
                        match p.format {
                            5 => (*p.data.cast::<f64>(), false, 0),
                            3 => (0.0, *p.data.cast::<c_int>() != 0, 0),
                            4 => (0.0, false, *p.data.cast::<i64>()),
                            1 => {
                                let curve = CStr::from_ptr(*p.data.cast::<*const c_char>());
                                (0.0, matches!(curve.to_bytes(), b"pq" | b"hlg"), 0)
                            }
                            _ => continue,
                        }
                    };
                    match e.about {
                        1 => tell(Event::At(number)),
                        2 => tell(Event::Length(number)),
                        3 => tell(Event::Paused(flag)),
                        4 => tell(Event::Ended(flag)),
                        8 => tell(Event::Hdr(flag)),
                        9 => tell(Event::Peak(number)),
                        n => {
                            let v = u32::try_from(whole).unwrap_or(0);
                            match n {
                                5 => size.0 = v,
                                6 => size.1 = v,
                                _ => size.2 = v,
                            }
                            if size.0 > 0 && size.1 > 0 {
                                // (as it's shown: one on its side is turned while it's drawn)
                                let (w, h) = (size.0, size.1);
                                let on_side = size.2 % 180 == 90;
                                let (w, h) = if on_side { (h, w) } else { (w, h) };
                                tell(Event::Size(w, h, size.2));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub fn wake(&self) {
        // SAFETY: may be called at any time.
        unsafe { (self.lib.wakeup)(self.handle) }
    }
}

/// To the nearest of these. (Grey and RGB have nothing to share: they're here to stay what they are.)
const OWN_COLOURS: &str = "lavfi=[format=yuv444p|yuv444p10le|yuv444p12le|yuv444p16le\
    |gray|gray10le|gray12le|gray16le|gbrp|gbrp10le|gbrp12le|gbrp16le]";

type Told = Box<dyn Fn() + Send + Sync>;

unsafe extern "C" fn told(with: *mut c_void) {
    // SAFETY: the `told` of a `Picture`, which outlives the callback.
    unsafe { (*with.cast::<Told>())() }
}

/// What draws a player's video: into memory, or with OpenGL.
pub struct Picture {
    mpv: Arc<Mpv>,
    context: Handle,
    /// (its place in memory must stay, so it's in a box)
    _told: Box<Told>,
}

// SAFETY: used by one thread at a time (it isn't Sync).
unsafe impl Send for Picture {}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: before the player itself, which `mpv` keeps until after this.
        unsafe {
            (self.mpv.lib.r_callback)(self.context, None, std::ptr::null_mut());
            (self.mpv.lib.r_free)(self.context);
        }
    }
}

impl Picture {
    fn with(mpv: &Arc<Mpv>, mut params: Vec<Param>, tell: Told) -> Option<Picture> {
        params.push(Param {
            kind: 0,
            data: std::ptr::null_mut(),
        });
        let mut context = std::ptr::null_mut();
        let boxed = Box::new(tell);
        // SAFETY: a list ended by 0, whose things live through the call.
        unsafe {
            if (mpv.lib.r_create)(&mut context, mpv.handle, params.as_mut_ptr()) < 0 {
                return None;
            }
            let at: *const Told = &*boxed;
            (mpv.lib.r_callback)(context, Some(told), at.cast_mut().cast());
        }
        Some(Picture {
            mpv: mpv.clone(),
            context,
            _told: boxed,
        })
    }

    /// `tell` is called (from any thread) when there may be a new picture. To be made before it plays.
    pub fn in_memory(mpv: &Arc<Mpv>, tell: Told) -> Option<Picture> {
        let api = Param {
            kind: 1,
            data: c"sw".as_ptr().cast_mut().cast(),
        };
        // (it can't turn one here, and an older mpv, as Ubuntu 24.04 has it, ends the whole app when
        // it's asked to draw one that's on its side)
        mpv.command(&["set", "video-rotate", "no"]);
        // (Nor may it be given colours that several pixels share, as most videos have them: what mpv
        // scales with there, zimg, asks for an odd number of columns in versions after 3.0.6, and mpv
        // ends the whole app over that. openSUSE Tumbleweed has such a one, 2026-12-31. So every pixel
        // gets a colour of its own first, by FFmpeg; light and range stay as they are. Without zimg, as
        // Photos' own mpv on Windows is, there's no need.)
        if cfg!(not(windows)) {
            mpv.command(&["set", "vf", OWN_COLOURS]);
        }
        Self::with(mpv, vec![api], tell)
    }

    /// With the OpenGL context that's current now, and must be at every other call too.
    pub fn with_gl(
        mpv: &Arc<Mpv>,
        address: &dyn Fn(&CStr) -> *const c_void,
        tell: Told,
    ) -> Option<Picture> {
        unsafe extern "C" fn ask(with: *mut c_void, name: *const c_char) -> *mut c_void {
            // SAFETY: the reference below, alive during the call that asks; a name ended by 0.
            unsafe {
                let f = &*with.cast::<&dyn Fn(&CStr) -> *const c_void>();
                f(CStr::from_ptr(name)).cast_mut()
            }
        }
        let mut address = address;
        let mut init = GlInit {
            address: ask,
            with: (&raw mut address).cast(),
        };
        let params = vec![
            Param {
                kind: 1,
                data: c"opengl".as_ptr().cast_mut().cast(),
            },
            Param {
                kind: 2,
                data: (&raw mut init).cast(),
            },
        ];
        Self::with(mpv, params, tell)
    }

    /// There's a new picture to draw.
    pub fn is_new(&self) -> bool {
        // SAFETY: the context is alive.
        unsafe { (self.mpv.lib.r_update)(self.context) & 1 != 0 }
    }

    /// `w` and `h` as it's shown. (With OpenGL mpv turns it itself; here it doesn't.)
    pub fn draw(&self, w: u32, h: u32, turn: u32) -> Option<RgbaImage> {
        use image::imageops::{rotate90, rotate180, rotate270};
        match turn % 360 {
            90 => self.draw_flat(h, w).map(|i| rotate90(&i)),
            180 => self.draw_flat(w, h).map(|i| rotate180(&i)),
            270 => self.draw_flat(h, w).map(|i| rotate270(&i)),
            _ => self.draw_flat(w, h),
        }
    }

    fn draw_flat(&self, w: u32, h: u32) -> Option<RgbaImage> {
        let mut size = [w as c_int, h as c_int];
        let mut stride = w as usize * 4;
        let mut out = vec![0u8; stride * h as usize];
        let mut params = [
            Param {
                kind: 17,
                data: size.as_mut_ptr().cast(),
            },
            Param {
                kind: 18,
                data: c"rgb0".as_ptr().cast_mut().cast(),
            },
            Param {
                kind: 19,
                data: (&raw mut stride).cast(),
            },
            Param {
                kind: 20,
                data: out.as_mut_ptr().cast(),
            },
            Param {
                kind: 0,
                data: std::ptr::null_mut(),
            },
        ];
        // SAFETY: a buffer of that size, with rows of that length.
        let ok = unsafe { (self.mpv.lib.r_render)(self.context, params.as_mut_ptr()) } >= 0;
        // (the fourth byte is left as it was)
        for p in out.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        ok.then(|| RgbaImage::from_raw(w, h, out)).flatten()
    }

    /// Into an OpenGL framebuffer with that `format`, its first row at the top. Never waits.
    pub fn draw_into(&self, fbo: i32, w: u32, h: u32, format: u32) {
        let mut target = Fbo {
            fbo,
            w: w as c_int,
            h: h as c_int,
            format: format as c_int,
        };
        let mut wait: c_int = 0;
        let mut params = [
            Param {
                kind: 3,
                data: (&raw mut target).cast(),
            },
            Param {
                kind: 12,
                data: (&raw mut wait).cast(),
            },
            Param {
                kind: 0,
                data: std::ptr::null_mut(),
            },
        ];
        // SAFETY: the context's OpenGL is current; the framebuffer is that big.
        unsafe { (self.mpv.lib.r_render)(self.context, params.as_mut_ptr()) };
    }
}

/// Why there's no picture of a video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoStill {
    /// It can't be played.
    Broken,
    /// It took too long this time (a drive that slept, a slow network), or there's no player; or Windows has
    /// nothing that opens it; or it ended Photos before, and this version doesn't try it again.
    NotNow,
}

/// A picture from near a video's start, no side longer than `most`.
pub fn still(file: &Path, most: u32) -> Result<RgbaImage, NoStill> {
    still_with(super::tried::notes(), file, most)
}

fn still_with(notes: &Notes, file: &Path, most: u32) -> Result<RgbaImage, NoStill> {
    // (a second in, or in a short one a tenth of the way: the very start is often black)
    static TWO: OnceLock<(Mutex<u32>, Condvar)> = OnceLock::new();
    let (free, freed) = TWO.get_or_init(|| (Mutex::new(2), Condvar::new()));
    {
        // (at most two at once: each needs memory for its video)
        let mut n = free.lock().unwrap_or_else(|e| e.into_inner());
        while *n == 0 {
            n = freed.wait(n).unwrap_or_else(|e| e.into_inner());
        }
        *n -= 1;
    }
    // (an address is another one each time: it wouldn't be known again)
    let address = file.to_str().is_some_and(is_address);
    let open = (!address).then(|| notes.begin(file));
    let img = match open {
        Some(None) => Err(NoStill::NotNow),
        _ => one_still(file, most),
    };
    drop(open);
    *free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    freed.notify_one();
    img
}

fn one_still(file: &Path, most: u32) -> Result<RgbaImage, NoStill> {
    // (it only fails when the file can't be got at)
    let seconds = match file.to_str().filter(|f| is_address(f)) {
        Some(_) => None,
        None => {
            let it = super::movie::from_path(file).map_err(|_| NoStill::NotNow)?;
            it.seconds
        }
    };
    let start = seconds.map_or(1.0, |s| (s / 10.0).min(1.5));
    let mpv = Mpv::new(&[
        ("pause", "yes"),
        ("start", &format!("{start:.2}")),
        ("hr-seek", "no"),
        ("aid", "no"),
        ("sid", "no"),
        ("ao", "null"),
        ("hwdec", "no"),
        ("vd-lavc-threads", "2"),
        ("sws-scaler", "bilinear"),
        ("demuxer-max-bytes", "16MiB"),
    ])
    .ok_or(NoStill::NotNow)?;
    let news = Arc::new((Mutex::new(0u32), Condvar::new()));
    let tell = news.clone();
    let picture = Picture::in_memory(
        &mpv,
        Box::new(move || {
            *tell.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
            tell.1.notify_one();
        }),
    )
    .ok_or(NoStill::NotNow)?;
    mpv.play(file);
    let (stop, seen) = (Arc::default(), Arc::new(Mutex::new((None, None))));
    let (heard, player, end) = (seen.clone(), mpv.clone(), Arc::clone(&stop));
    let ear = std::thread::spawn(move || {
        player.listen(end, |e| {
            let mut s = heard.lock().unwrap_or_else(|e| e.into_inner());
            match e {
                Event::Size(w, h, turn) => s.0 = Some((w, h, turn)),
                // (what comes after it gave the reason is only that there's nothing)
                Event::Failed => s.1 = s.1.or(Some(NoStill::Broken)),
                Event::Hevc(Why::Missing | Why::Refused) => s.1 = Some(NoStill::NotNow),
                _ => {}
            }
        });
    });
    let until = Instant::now() + Duration::from_secs(12);
    let mut out = Err(NoStill::NotNow);
    let mut drawable = false;
    let mut settled = Instant::now();
    #[cfg(windows)]
    let mut ended = None;
    while Instant::now() < until {
        if !drawable && picture.is_new() {
            drawable = true;
            // (what it's like arrives beside it: the turn may come a moment after the size)
            settled = Instant::now() + Duration::from_millis(30);
        }
        let (size, failed) = *seen.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(why) = failed {
            out = Err(why);
            // (mpv says that it ended before it says why)
            #[cfg(windows)]
            if why == NoStill::Broken {
                let at = *ended.get_or_insert_with(Instant::now);
                if at.elapsed() < Duration::from_millis(100) {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
            }
            break;
        }
        if let (true, Some((w, h, turn))) = (drawable && Instant::now() >= settled, size) {
            let k = (f64::from(most) / f64::from(w.max(h))).min(1.0);
            let side = |v: u32| ((f64::from(v) * k).round() as u32).max(1);
            out = picture.draw(side(w), side(h), turn).ok_or(NoStill::NotNow);
            break;
        }
        let n = news.0.lock().unwrap_or_else(|e| e.into_inner());
        drop(news.1.wait_timeout(n, Duration::from_millis(20)));
    }
    stop.store(true, std::sync::atomic::Ordering::Release);
    mpv.wake();
    let _ = ear.join();
    drop(picture);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up video: left half red, right half blue. None without ffmpeg.
    fn sample(dir: &Path, name: &str, more: &[&str]) -> Option<std::path::PathBuf> {
        let f = dir.join(name);
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("color=red:s=320x360:r=25:d=2[a];color=blue:s=320x360:r=25:d=2[b];[a][b]hstack")
            .args(["-pix_fmt", "yuv420p"])
            .args(more)
            .arg(&f)
            .status()
            .is_ok_and(|s| s.success());
        ok.then_some(f)
    }

    #[test]
    fn a_picture_of_a_video() {
        let d = tempfile::tempdir().unwrap();
        let (true, Some(f)) = (there(), sample(d.path(), "a.mkv", &["-c:v", "mpeg4"])) else {
            eprintln!("no mpv or ffmpeg here: not tested");
            return;
        };
        let img = still(&f, 512).expect("a picture");
        assert_eq!(img.dimensions(), (512, 288));
        let (l, r) = (img.get_pixel(100, 140).0, img.get_pixel(400, 140).0);
        assert!(l[0] > 200 && l[2] < 60 && l[3] == 255, "{l:?}");
        assert!(r[2] > 200 && r[0] < 60, "{r:?}");
        // on its side: shown upright
        let t = d.path().join("t.mp4");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-display_rotation", "90", "-i"])
            .arg(&f)
            .args(["-c", "copy"])
            .arg(&t)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            let img = still(&t, 512).expect("a turned picture");
            assert_eq!(img.dimensions(), (288, 512));
            let (a, b) = (img.get_pixel(140, 60).0, img.get_pixel(140, 450).0);
            assert!(a[2] > 200 && b[0] > 200, "a turn to the left: {a:?} {b:?}");
        }
        std::fs::write(d.path().join("x.mp4"), "not a video").unwrap();
        assert!(still(&d.path().join("x.mp4"), 512).is_err());
    }

    /// What mpv scales has a colour for every pixel, and is otherwise as it was.
    #[cfg(not(windows))]
    #[test]
    fn colour_at_full_width_is_all_mpv_scales() {
        let d = tempfile::tempdir().unwrap();
        let kinds = [
            ("yuv420p", "yuv444p"),
            ("yuv422p10le", "yuv444p10"),
            ("gray", "gray"),
        ];
        for (of, is) in kinds {
            let more = ["-pix_fmt", of, "-c:v", "ffv1"];
            let (true, Some(f)) = (there(), sample(d.path(), &format!("{of}.mkv"), &more)) else {
                eprintln!("no mpv or ffmpeg here: not tested");
                return;
            };
            let mpv = Mpv::new(&[("pause", "yes"), ("ao", "null"), ("hwdec", "no")]).unwrap();
            let picture = Picture::in_memory(&mpv, Box::new(|| {})).unwrap();
            mpv.play(&f);
            let until = Instant::now() + Duration::from_secs(12);
            while !picture.is_new() {
                assert!(Instant::now() < until, "no picture of {of}");
                std::thread::sleep(Duration::from_millis(10));
            }
            let got = mpv.text(c"video-out-params/pixelformat").unwrap();
            assert_eq!(got, is, "of {of}");
        }
    }

    #[test]
    fn a_video_that_ended_photos_has_no_picture() {
        let d = tempfile::tempdir().unwrap();
        let one = |n| sample(d.path(), n, &["-c:v", "mpeg4"]);
        let (true, Some(bad), Some(good)) = (there(), one("bad.mkv"), one("good.mkv")) else {
            eprintln!("no mpv or ffmpeg here: not tested");
            return;
        };
        let dir = d.path().join("notes");
        crate::engine::tried::tests::crash_over(&dir, &bad);
        crate::engine::tried::tests::crash_over(&dir, &bad);
        let notes = Notes::new(dir);
        // (not broken: that would be kept in mind for good, whatever version comes)
        assert_eq!(still_with(&notes, &bad, 512), Err(NoStill::NotNow));
        assert!(still_with(&notes, &good, 512).is_ok());
    }
}
