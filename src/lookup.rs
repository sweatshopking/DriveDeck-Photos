// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The exact place (a street, a park, a beach) from OpenStreetMap's Nominatim. Only when turned on,
//! and only for a photo that's opened: its server learns roughly where that one was taken, and its
//! rules allow no looking up in the background. One question a second at most, answers are kept
//! (library), and the server can be changed in the settings file ("place_server").

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

pub const SERVER: &str = "https://nominatim.openstreetmap.org/reverse";
const AGENT: &str = concat!("DriveDeck-Photos/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Exact {
    /// "Eastern Beaches Coastal Walk, Bondi Beach"; empty when it knows of nothing there.
    pub name: String,
    /// Every name in the answer, for search. Never a house number or a postcode.
    pub words: String,
}

/// When the next question may be asked.
static NEXT: Mutex<Option<Instant>> = Mutex::new(None);

/// Asks about a spot (thousandths of a degree). `wanted` is checked again after the wait: photos
/// that were only flicked past are never asked about. None: not asked, or no answer.
pub fn ask(server: &str, spot: (i32, i32), wanted: &dyn Fn() -> bool) -> Option<Exact> {
    std::thread::sleep(Duration::from_millis(800));
    if !wanted() {
        return None;
    }
    let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = *next {
        let wait = t.saturating_duration_since(Instant::now());
        // (told to slow down: not now)
        if wait > Duration::from_secs(5) {
            return None;
        }
        std::thread::sleep(wait);
    }
    if !wanted() || !crate::settings::online() {
        return None;
    }
    let got = ureq::get(server)
        .config()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .query("format", "jsonv2")
        .query("zoom", "18")
        .query("accept-language", "en")
        .query("lat", format!("{:.3}", f64::from(spot.0) / 1000.0))
        .query("lon", format!("{:.3}", f64::from(spot.1) / 1000.0))
        .header("User-Agent", AGENT)
        .call();
    let (pause, text) = match got {
        Ok(mut r) => (
            Duration::from_millis(1100),
            r.body_mut()
                .with_config()
                .limit(1 << 20)
                .read_to_string()
                .ok(),
        ),
        // (too many questions, or not welcome: leave it alone for a while)
        Err(ureq::Error::StatusCode(_)) => (Duration::from_secs(600), None),
        Err(_) => (Duration::from_secs(5), None),
    };
    *next = Some(Instant::now() + pause);
    drop(next);
    read(&text?)
}

fn read(text: &str) -> Option<Exact> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v.get("error").is_some() {
        // (it answered: there's nothing there. Kept, so it isn't asked again)
        return Some(Exact::default());
    }
    let address = v.get("address")?.as_object()?;
    let get = |keys: &[&str]| {
        keys.iter()
            .filter_map(|k| address.get(*k).and_then(Value::as_str))
            .find(|s| !s.is_empty())
    };
    let own = v["name"].as_str().filter(|s| !s.is_empty());
    let street = get(&["road", "pedestrian", "path", "footway", "track", "cycleway"]);
    let area = get(&[
        "suburb",
        "quarter",
        "neighbourhood",
        "village",
        "hamlet",
        "town",
        "city",
    ]);
    let mut parts: Vec<&str> = Vec::new();
    for p in [own.or(street), area].into_iter().flatten() {
        if !parts.contains(&p) {
            parts.push(p);
        }
    }
    let mut words: Vec<&str> = own.into_iter().collect();
    for (k, v) in address {
        let skip = ["house_number", "postcode", "country_code"].contains(&k.as_str())
            || k.starts_with("ISO3166");
        if let Some(v) = v.as_str().filter(|v| !skip && !words.contains(v)) {
            words.push(v);
        }
    }
    Some(Exact {
        name: parts.join(", "),
        words: words.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_answer_without_house_numbers() {
        let e = read(
            r#"{"name": "", "address": {"house_number": "12", "road": "Coastal Walk", "suburb": "Bondi Beach",
                "city": "Sydney", "ISO3166-2-lvl4": "AU-NSW", "postcode": "2026", "country": "Australia", "country_code": "au"}}"#,
        )
        .unwrap();
        assert_eq!(e.name, "Coastal Walk, Bondi Beach");
        assert!(e.words.contains("Sydney") && e.words.contains("Australia"));
        assert!(!e.words.contains("12") && !e.words.contains("2026") && !e.words.contains("AU-"));
        let e = read(r#"{"name": "The Studio", "address": {"amenity": "The Studio", "suburb": "Sydney", "city": "Sydney"}}"#).unwrap();
        assert_eq!(
            (e.name.as_str(), e.words.as_str()),
            ("The Studio, Sydney", "The Studio\nSydney")
        );
        assert_eq!(
            read(r#"{"error": "Unable to geocode"}"#),
            Some(Exact::default())
        );
        assert_eq!(read("<html>busy</html>"), None);
        assert_eq!(read("{}"), None);
    }

    #[test]
    fn asks_only_when_wanted_and_backs_off() {
        // (an address nothing answers at: reaching it would fail differently, and slowly)
        assert_eq!(ask("http://127.0.0.1:9/", (0, 0), &|| false), None);
        assert!(NEXT.lock().unwrap().is_none(), "nothing was sent");

        // one that stays open is asked about, with the rounded place and the app's name only
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/reverse", server.local_addr().unwrap());
        let asked = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let mut seen = Vec::new();
            for (status, body) in [
                ("200 OK", r#"{"name": "The Pier", "address": {}}"#),
                ("429 Slow", ""),
            ] {
                let (mut c, _) = server.accept().unwrap();
                let mut b = [0; 4096];
                let n = c.read(&mut b).unwrap();
                seen.push(String::from_utf8_lossy(&b[..n]).to_string());
                write!(
                    c,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            seen
        });
        let e = ask(&url, (47620, -122370), &|| true).unwrap();
        assert_eq!(e.name, "The Pier");
        assert_eq!(ask(&url, (1, 2), &|| true), None, "told to slow down");
        let began = Instant::now();
        assert_eq!(ask(&url, (3, 4), &|| true), None, "so it doesn't ask again");
        assert!(began.elapsed() < Duration::from_secs(3));
        let seen = asked.join().unwrap();
        assert!(seen[0].contains("lat=47.620&lon=-122.370 "), "{}", seen[0]);
        assert!(
            seen[0]
                .to_lowercase()
                .contains("user-agent: drivedeck-photos/")
        );
    }
}
