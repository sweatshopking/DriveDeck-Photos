// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Adding an account, and taking it off again: a OneDrive, or a person's own Nextcloud server. Either way
//! they sign in on the service's own page in their browser, so no password is ever typed into Photos.
//!
//! One question at a time (ui/connect.slint shows a page of words, choices or a field, and buttons).
//! What takes a while runs on threads; whatever they find counts only while the same try is still going on.

use super::*;
use crate::storage::{self, onedrive};
use drivedeck_core::nextcloud::{self as nc, NoServer, Server, Wrong};
use drivedeck_core::signin::{self, Client, SignIn};
use drivedeck_core::{cloud, graph, tr};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

/// Where in the questions someone is: what the buttons mean.
#[derive(Default, Clone)]
enum At {
    #[default]
    Choosing,
    /// The address of a server is asked for.
    Address,
    /// Something about that server has to be said yes to first.
    Sure(String, Option<String>),
    /// It's being signed in to in the browser: that page.
    Browser(String),
    /// The program that signs in to OneDrive isn't there.
    NoClient,
    /// Take this one off?
    Off(String),
    Done,
}

static AT: Mutex<At> = Mutex::new(At::Choosing);
/// Which try is going on: threads of an earlier one stop.
static TRY: AtomicU64 = AtomicU64::new(0);
/// The address someone copied for the client to finish with.
static PASTED: Mutex<Option<String>> = Mutex::new(None);

fn at() -> At {
    AT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_at(a: At) {
    *AT.lock().unwrap_or_else(|e| e.into_inner()) = a;
}

fn another_try() -> u64 {
    TRY.fetch_add(1, Ordering::AcqRel) + 1
}

/// What one page shows.
#[derive(Default)]
struct Page {
    title: String,
    text: String,
    error: String,
    field: String,
    main: String,
    other: String,
    waits: bool,
}

fn show(ui: &PhotosWindow, p: Page) {
    let q = ui.global::<U>();
    q.set_choices(ModelRc::default());
    q.set_title(p.title.into());
    q.set_text(p.text.into());
    q.set_error(p.error.into());
    q.set_field(p.field.into());
    q.set_main(p.main.into());
    q.set_other(p.other.into());
    q.set_waits(p.waits);
    q.set_open(true);
}

/// From a thread: shows a page, if this is still the try that's going on. Says whether it was.
fn tell(me: u64, to: At, p: Page) -> bool {
    if TRY.load(Ordering::Acquire) != me {
        return false;
    }
    let _ = slint::invoke_from_event_loop(move || {
        if TRY.load(Ordering::Acquire) == me {
            set_at(to);
            with(|_, ui| show(ui, p));
        }
    });
    true
}

pub(super) fn connect(ui: &PhotosWindow) {
    let q = ui.global::<U>();
    q.on_said(|text, which| {
        match which {
            1 => nc::named(&text),
            2 => storage::said_of_all(["nextcloud:", "/"], text.to_string()),
            _ => text.to_string(),
        }
        .into()
    });
    q.on_begin(|| {
        with(|_, ui| choose(ui));
    });
    q.on_pick(|i| {
        with(|_, ui| match i {
            0 => onedrive_now(ui),
            _ => ask_address(ui, String::new()),
        });
    });
    q.on_go(|typed| {
        with(|_, ui| go(ui, typed.trim()));
    });
    q.on_do_other(|| {
        with(|_, ui| match at() {
            At::Sure(..) => ask_address(ui, String::new()),
            At::NoClient => onedrive_now(ui),
            At::Browser(page) => {
                std::thread::spawn(move || crate::desktop::open_link(&page));
            }
            _ => {}
        });
    });
    q.on_closed(|| {
        another_try();
        with(|_, ui| {
            ui.global::<U>().set_open(false);
            ui.invoke_take_keys();
        });
    });
}

fn choose(ui: &PhotosWindow) {
    another_try();
    if !crate::settings::online() {
        set_at(At::Done);
        return show(
            ui,
            Page {
                title: tr!("Photos is set to stay offline"),
                text: tr!("Turn off “Stay offline” in Options to add an account."),
                ..Page::default()
            },
        );
    }
    if !storage::ONEDRIVE_SIGN_IN {
        // (nothing to choose from)
        ui.global::<U>().set_typed(Default::default());
        return ask_address(ui, String::new());
    }
    set_at(At::Choosing);
    ui.global::<U>().set_typed(Default::default());
    show(
        ui,
        Page {
            title: tr!("Add an account"),
            text: tr!(
                "You sign in on its own page in your browser. Photos never sees your password, and your photos stay where they are."
            ),
            ..Page::default()
        },
    );
    let both: Vec<slint::SharedString> = vec!["OneDrive".into(), "Nextcloud".into()];
    ui.global::<U>()
        .set_choices(ModelRc::new(VecModel::from(both)));
}

fn go(ui: &PhotosWindow, typed: &str) {
    match at() {
        At::Address => match nc::address(typed) {
            Some(_) => look_up(ui, typed.to_string(), None, false),
            None => ui
                .global::<U>()
                .set_error(tr!("That isn't the address of a server.").into()),
        },
        At::Sure(at, certificate) => look_up(ui, at, certificate, true),
        At::Browser(_) if !ui.global::<U>().get_field().is_empty() => {
            *PASTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(typed.to_string());
        }
        At::NoClient => {
            std::thread::spawn(|| crate::desktop::open_link(signin::INSTALL_PAGE));
        }
        At::Off(id) => take_off(ui, id),
        _ => {}
    }
}

/// One moment: something is asked for.
fn wait(ui: &PhotosWindow, title: String) {
    show(
        ui,
        Page {
            title,
            text: tr!("One moment…"),
            waits: true,
            ..Page::default()
        },
    );
}

fn in_browser(title: String, page: &str) -> Page {
    Page {
        title,
        text: tr!(
            "Your browser opens the page where you sign in. Come back here afterwards: this goes on by itself."
        ),
        other: if page.is_empty() {
            String::new()
        } else {
            tr!("Open the page again")
        },
        waits: true,
        ..Page::default()
    }
}

/// Photos looks at the accounts there are now.
fn look_again() {
    let _ = slint::invoke_from_event_loop(|| {
        let st = crate::settings::load();
        use_sources(sources::chosen(&st, &storage::accounts()));
        // (one that's signed in to again has been waiting)
        crate::online::look_again();
        with(|s, ui| {
            if ui.get_options() {
                show_options(s, ui);
            }
        });
    });
}

/// An account that's just been connected is shown, whatever was before.
fn turn_on(id: &str) {
    let mut st = crate::settings::load();
    st.accounts_off.retain(|a| a != id);
    crate::settings::save(&st);
}

// ---- Nextcloud ----

fn ask_address(ui: &PhotosWindow, error: String) {
    another_try();
    set_at(At::Address);
    show(ui, address_page(error));
}

fn address_page(error: String) -> Page {
    Page {
        title: tr!("Where is your Nextcloud?"),
        text: tr!(
            "Type its address, or copy it from your browser while your files are open there."
        ),
        error,
        field: "cloud.example.com".into(),
        main: tr!("Next"),
        ..Page::default()
    }
}

/// `sure`: this very address was found before, and what was wrong with it was said yes to; else it's as
/// someone typed it.
fn look_up(ui: &PhotosWindow, at: String, certificate: Option<String>, sure: bool) {
    let me = another_try();
    wait(ui, tr!("Looking for your server…"));
    std::thread::spawn(move || {
        match if sure {
            nc::look_up(&at, certificate.as_deref())
        } else {
            nc::look_for(&at)
        } {
            Err(NoServer::Words(why)) => {
                tell(me, At::Address, address_page(why));
            }
            Err(NoServer::Certificate(at, shown)) => {
                let host = at.split("://").nth(1).unwrap_or(&at).to_string();
                let why = match shown.wrong {
                    Wrong::Unknown => tr!(
                        "{} shows a certificate that it made itself, or that nobody this computer knows vouches for. Many servers at home do.",
                        host
                    ),
                    Wrong::Date => tr!("The certificate of {} has run out.", host),
                    Wrong::Name => tr!("The certificate of {} is for another address.", host),
                    Wrong::Other => tr!("The certificate of {} can't be trusted.", host),
                };
                let text = tr!(
                    "{} It's also what you'd see if someone were listening in. Only go on if this is your server's fingerprint:\n\n{}",
                    why,
                    shown.fingerprint
                );
                let p = Page {
                    title: tr!("Is this your server?"),
                    text,
                    main: tr!("Yes, connect"),
                    other: tr!("Another address"),
                    ..Page::default()
                };
                tell(me, At::Sure(at, Some(shown.fingerprint)), p);
            }
            Ok(s) if s.open_to_all() && !sure => {
                let p = Page {
                    title: tr!("That connection isn't private"),
                    text: tr!(
                        "The address starts with http://, so others on the same network could see your photos and use your sign-in. Only go on if the server is in your own home, or you reach it through a VPN."
                    ),
                    main: tr!("Connect anyway"),
                    other: tr!("Another address"),
                    ..Page::default()
                };
                tell(me, At::Sure(s.at, s.certificate), p);
            }
            Ok(s) => sign_in(me, &s),
        }
    });
}

fn sign_in(me: u64, server: &Server) {
    let title = tr!("Sign in to your Nextcloud");
    let started = match nc::sign_in(server, "DriveDeck Photos") {
        Ok(s) => s,
        Err(e) => {
            tell(me, At::Address, address_page(e.words));
            return;
        }
    };
    let page = in_browser(title, &started.page);
    if !tell(me, At::Browser(started.page.clone()), page) {
        return;
    }
    crate::desktop::open_link(&started.page);
    let from = std::time::Instant::now();
    let account = loop {
        std::thread::sleep(Duration::from_millis(1500));
        if TRY.load(Ordering::Acquire) != me {
            return;
        }
        match started.done() {
            Ok(Some(a)) => break a,
            // (the server waits for twenty minutes)
            _ if from.elapsed() > Duration::from_secs(20 * 60) => {
                let late = tr!("That took too long. Try again.");
                tell(me, At::Address, address_page(late));
                return;
            }
            // (no network for a moment)
            Ok(None) => {}
            Err(e) if e.status == 0 || e.status >= 429 => {}
            Err(e) => {
                tell(me, At::Address, address_page(e.words));
                return;
            }
        }
    };
    // (called off at the last moment: the server needn't keep what it just gave)
    if TRY.load(Ordering::Acquire) != me {
        if nc::account(&account.id()).is_none() {
            account.sign_out("photos");
        }
        return;
    }
    if let Err(e) = account.keep() {
        let why = tr!("It can't be kept on this computer: {}", e);
        tell(me, At::Address, address_page(why));
        return;
    }
    account.used_by("photos", true);
    let id = account.id();
    let mut more = Vec::new();
    // (OneDrive as one of the server's folders: all in it would be here twice)
    let twice: Vec<String> = match account.list("") {
        Ok((_, inside)) if storage::accounts().iter().any(|a| !nc::is_id(&a.id)) => inside
            .iter()
            .filter(|e| e.kind == nc::Kind::External && e.mounted_here)
            .filter(|e| e.name().to_lowercase().contains("onedrive"))
            .map(|e| e.path.clone())
            .collect(),
        _ => Vec::new(),
    };
    let mut st = crate::settings::load();
    for f in &twice {
        let it = (id.clone(), format!("{f}/"));
        if !st.left_out.contains(&it) {
            st.left_out.push(it);
        }
    }
    crate::settings::save(&st);
    if !twice.is_empty() {
        more.push(tr!(
            "The folder {} was left out, so nothing is here twice. You can show it in Options.",
            twice.join(", ")
        ));
    }
    if account.can().is_ok_and(|c| !c.bin) {
        more.push(tr!(
            "Your server has no recycle bin. Photos keeps what you delete there on this computer for 30 days, so you can still undo it."
        ));
    }
    connected(me, &id, more);
}

fn connected(me: u64, id: &str, more: Vec<String>) {
    turn_on(id);
    look_again();
    let mut text = vec![tr!("Your photos appear as they're found.")];
    text.extend(more);
    let p = Page {
        title: tr!("Connected"),
        text: text.join("\n\n"),
        ..Page::default()
    };
    tell(me, At::Done, p);
}

// ---- OneDrive ----

fn onedrive_now(ui: &PhotosWindow) {
    let me = another_try();
    set_at(At::Choosing);
    let title = tr!("Sign in to OneDrive");
    ui.global::<U>().set_typed(Default::default());
    wait(ui, title.clone());
    std::thread::spawn(move || {
        let needs = tr!(
            "Photos signs in with a free program, the OneDrive Client for Linux. It only signs in: it doesn't sync or copy anything for Photos."
        );
        let none = |text: String| Page {
            title: tr!("One more program is needed"),
            text,
            main: tr!("How to get it"),
            other: tr!("Try again"),
            ..Page::default()
        };
        let client = match signin::client() {
            Client::Fine(c) => c,
            Client::Missing => {
                tell(me, At::NoClient, none(needs));
                return;
            }
            Client::TooOld(v) => {
                let old = tr!(
                    "The one on this computer is too old ({}): it has to be version 2.5 or newer.",
                    v
                );
                tell(me, At::NoClient, none(format!("{needs} {old}")));
                return;
            }
        };
        let failed = |why: String| {
            let p = Page {
                title: tr!("Signing in didn't work"),
                text: why,
                other: tr!("Try again"),
                ..Page::default()
            };
            tell(me, At::NoClient, p);
        };
        // (also when it's one that has to sign in again: called off, that one is as it was; and should it
        // be somebody else this time, theirs isn't taken for its photos)
        let dir = match onedrive::new_own() {
            Ok(d) => d,
            Err(e) => return failed(tr!("It can't be kept on this computer: {}", e)),
        };
        // (called off, or it failed: nothing of it stays)
        let done = browser_sign_in(me, &client, &dir, &title);
        let id = dir.to_string_lossy().into_owned();
        match done {
            Some(Ok(())) => {}
            other => {
                onedrive::forget_own(&id);
                if let Some(Err(why)) = other {
                    failed(why);
                }
                return;
            }
        }
        let id = match know(&dir) {
            Ok(id) => id,
            Err(why) => {
                onedrive::forget_own(&id);
                return failed(why);
            }
        };
        // (the same one may be here already, from DriveDeck or from before)
        let now = storage::accounts();
        if now.iter().any(|a| a.id == id) {
            connected(me, &id, Vec::new());
        } else {
            let p = Page {
                title: tr!("That account is here already"),
                text: tr!("DriveDeck has it, and Photos shows its photos."),
                ..Page::default()
            };
            if let Some((_, there)) = onedrive::renamed(&now).iter().find(|r| r.0 == id) {
                turn_on(there);
            }
            look_again();
            tell(me, At::Done, p);
        }
    });
}

/// None: it was called off.
fn browser_sign_in(me: u64, client: &Path, dir: &Path, title: &str) -> Option<Result<(), String>> {
    let run = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(drivedeck_core::core::cache_home)
        .join("drivedeck-photos");
    *PASTED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let mut s = match SignIn::start(client, dir, &run) {
        Ok(s) => s,
        Err(e) => return Some(Err(tr!("Couldn't start the sign-in process: {}", e))),
    };
    let (mut page, mut asked) = (String::new(), false);
    tell(me, At::Browser(String::new()), in_browser(title.into(), ""));
    loop {
        std::thread::sleep(Duration::from_millis(400));
        if TRY.load(Ordering::Acquire) != me {
            return None;
        }
        if let Some(end) = s.ended() {
            return Some(end);
        }
        let wants = s.wants_address();
        let now = s.page().unwrap_or_default();
        let pasted = PASTED.lock().unwrap_or_else(|e| e.into_inner()).take();
        let mut error = String::new();
        if let Some(p) = pasted
            && let Err(e) = s.address(&p)
        {
            error = e;
        }
        if now != page || wants != asked || !error.is_empty() {
            (page, asked) = (now, wants);
            let mut p = in_browser(title.into(), &page);
            if wants {
                p.text = tr!(
                    "After you sign in, your browser ends on an empty page. Copy the whole address of that page and paste it here."
                );
                p.field = tr!("The address of the empty page");
                p.main = tr!("Go on");
                p.waits = false;
            }
            p.error = error;
            tell(me, At::Browser(page.clone()), p);
        }
    }
}

/// Finds out whose account it is, and whether it's one that's here already. Gives which one.
fn know(dir: &Path) -> Result<String, String> {
    let id = dir.to_string_lossy().into_owned();
    let top = |at: &Path| -> Result<(graph::Token, String), String> {
        let t = graph::token(at)?;
        let url = format!("{}/root?$select=id", cloud::drive(&t, None));
        let v = cloud::json(&t, &url).map_err(|e| e.words)?;
        let top = v["id"].as_str().ok_or(tr!("OneDrive didn't answer."))?;
        Ok((t, top.to_string()))
    };
    let (t, drive) = top(dir)?;
    let v = cloud::json(
        &t,
        &format!("{}?$select=driveType,owner", cloud::drive(&t, None)),
    )
    .map_err(|e| e.words)?;
    let kind = match v["driveType"].as_str() {
        Some("personal") => "personal",
        _ => "business",
    };
    let whose = &v["owner"]["user"];
    let whose = whose["email"].as_str().or(whose["displayName"].as_str());
    // (what DriveDeck has is known by its drive too, before the two are compared)
    for a in onedrive::drivedecks() {
        if let Some(at) = onedrive::sign_in_of(&a.id)
            && !onedrive::knows_drive(&a.id)
            && let Ok((_, d)) = top(&at)
        {
            onedrive::note_drive(&a.id, Some(&d));
        }
    }
    // (signed in to once more, as a new one: the one from before gets it)
    if let Some(old) = onedrive::signed_in_again(dir, &drive).map_err(|e| e.to_string())? {
        return Ok(old);
    }
    // (two of a kind are told apart by whose they are)
    let named = |k: &str| match k {
        "personal" => tr!("Personal"),
        _ => tr!("Work or school"),
    };
    let taken = storage::accounts()
        .iter()
        .any(|a| a.id != id && a.name == named(kind));
    let name = whose.filter(|_| taken).unwrap_or("");
    onedrive::set_about(&id, kind, name).map_err(|e| e.to_string())?;
    onedrive::note_drive(&id, Some(&drive));
    Ok(id)
}

// ---- off again ----

/// Can this one be taken off here? (What's DriveDeck's is only ever not shown.)
pub(super) fn is_ours(id: &str) -> bool {
    nc::is_id(id) || onedrive::is_own(id)
}

/// The link beside an account in Options: signs in again when that's needed, else asks whether it goes.
pub(super) fn more(ui: &PhotosWindow, id: String) {
    if crate::online::refused(&id) {
        return match nc::account(&id) {
            Some(a) => look_up(ui, a.server.clone(), a.certificate.clone(), true),
            None => onedrive_now(ui),
        };
    }
    another_try();
    let name = storage::accounts()
        .into_iter()
        .find(|a| a.id == id)
        .map_or(String::new(), |a| a.name);
    let mut text = tr!(
        "Its photos aren't shown here any more. Nothing is deleted there. Your albums, names, and favourites stay, and are back when you connect it again."
    );
    if nc::account(&id).is_some_and(|a| a.used_by_others("photos")) {
        text = format!("{text} {}", tr!("DriveDeck goes on using it."));
    }
    set_at(At::Off(id));
    show(
        ui,
        Page {
            title: tr!("Disconnect {}?", name),
            text,
            main: tr!("Disconnect"),
            ..Page::default()
        },
    );
}

fn take_off(ui: &PhotosWindow, id: String) {
    another_try();
    ui.global::<U>().set_open(false);
    ui.invoke_take_keys();
    std::thread::spawn(move || {
        if let Some(a) = nc::account(&id) {
            // (DriveDeck needs it: it's only not shown here)
            if !a.sign_out("photos") {
                let mut st = crate::settings::load();
                sources::leave_out(&mut st, &id, "");
                crate::settings::save(&st);
            }
        } else {
            onedrive::forget_own(&id);
        }
        look_again();
        if let Ok(l) = Library::open(&library_file())
            && let Err(e) = l.forget_account(&id)
        {
            eprintln!("disconnect: {e}");
        }
        let _ = slint::invoke_from_event_loop(load);
    });
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    /// A client as it is where no browser can hand the sign-in back: it asks for the address of the page.
    const CLIENT: &str = r#"#!/bin/sh
case "$1" in --version) echo "onedrive v2.5.11"; exit;; esac
echo 'Go to https://login.microsoftonline.com/common/authorize?x=1 now'
echo 'Paste redirect URI here: '
read a
case "$a" in *code=bad*) echo invalid_grant;; *) echo "$a" > "$2/refresh_token";; esac
"#;

    /// Run by tools/test-online.sh, which starts the pretend OneDrive, in folders of its own.
    #[test]
    #[ignore]
    fn signs_in_to_onedrive_and_again_and_as_somebody_else() {
        let top = PathBuf::from(std::env::var("DDP_PRETEND").expect("run tools/test-online.sh"));
        let fake = std::env::var("LODG_TEST_MICROSOFT").unwrap();
        assert!(fake.starts_with("http://127.0.0.1:"));
        let client = top.join("onedrive");
        std::fs::write(&client, CLIENT).unwrap();
        std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o700)).unwrap();
        // SAFETY: the only test in this process, and nothing runs beside it yet.
        unsafe { std::env::set_var("DRIVEDECK_CLIENT", &client) };
        assert!(storage::accounts().is_empty(), "folders of its own");

        let ui = pretend::window(true);
        connect(&ui);
        let q = ui.global::<U>();
        let until = |what: &str, done: &dyn Fn() -> bool| {
            let from = Instant::now();
            while !done() {
                let at = (q.get_title(), q.get_text(), q.get_error());
                assert!(from.elapsed() < Duration::from_secs(20), "{what}: {at:?}");
                std::thread::sleep(Duration::from_millis(20));
                pretend::turn();
            }
        };
        let asked = || {
            q.invoke_begin();
            assert!(q.get_open() && q.get_choices().row_count() == 2);
            q.invoke_pick(0);
            assert!(q.get_waits());
            until("asks for the address", &|| !q.get_field().is_empty());
        };
        let ids = || -> Vec<String> { storage::accounts().into_iter().map(|a| a.id).collect() };
        let token =
            |id: &str| std::fs::read_to_string(Path::new(id).join("refresh_token")).unwrap();
        let folders = || {
            let all = std::fs::read_dir(
                drivedeck_core::core::config_home().join("drivedeck-photos/onedrive"),
            );
            all.map_or(0, |d| d.count())
        };

        // called off, and one that Microsoft doesn't take: nothing of them stays
        asked();
        q.invoke_closed();
        assert!(!q.get_open());
        until("the folder goes", &|| folders() == 0);
        asked();
        q.invoke_go("https://login.microsoftonline.com/".into());
        until("says that's not it", &|| !q.get_error().is_empty());
        q.invoke_go("https://login.microsoftonline.com/?code=bad".into());
        until("says it didn't work", &|| {
            q.get_title() == tr!("Signing in didn't work").as_str()
        });
        until("the folder goes", &|| folders() == 0);
        assert!(ids().is_empty());

        // called off, and straight away once more: the first one takes nothing from the second
        let connected = || until("connected", &|| q.get_title() == tr!("Connected").as_str());
        asked();
        q.invoke_closed();
        asked();
        std::thread::sleep(Duration::from_secs(1));
        q.invoke_go("https://login.microsoftonline.com/?code=first".into());
        // signed in, and its photos come
        connected();
        let first = ids();
        assert_eq!(first.len(), 1);
        until("its photos come", &|| {
            with(|s, _| s.all.iter().any(|i| i.account == first[0])) == Some(true)
        });
        q.invoke_closed();

        // its sign-in is made new now and then, or Microsoft would want another one after 90 days
        let at = Path::new(&first[0]);
        assert!(!onedrive::renew(at).unwrap(), "it's new");
        let file = std::fs::File::options()
            .write(true)
            .open(at.join("refresh_token"));
        let old = std::time::SystemTime::now() - Duration::from_secs(8 * 24 * 60 * 60);
        file.unwrap().set_modified(old).unwrap();
        assert!(onedrive::renew(at).unwrap());
        assert!(token(&first[0]).ends_with("first, renewed"));
        assert!(!onedrive::renew(at).unwrap());

        // the same one again: still one account, with the new sign-in
        asked();
        q.invoke_go("https://login.microsoftonline.com/?code=again".into());
        connected();
        assert_eq!(ids(), first);
        assert!(token(&first[0]).contains("again"));
        assert_eq!(folders(), 1);

        // somebody else: an account and a name of its own, and the first one is as it was
        asked();
        q.invoke_go("https://login.microsoftonline.com/?code=other".into());
        connected();
        let both = storage::accounts();
        assert_eq!(both.len(), 2);
        assert_ne!(both[0].name, both[1].name);
        assert!(token(&first[0]).contains("again"));
    }
}
