// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Photos' own settings (never DriveDeck's: those are only ever read).

use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings {
    /// The library's background is glass (the photos' light, blurred) instead of dark.
    pub glass_library: bool,
    /// Show maps in the viewer. Off until asked for: fetching one tells OpenStreetMap's server
    /// roughly where the photo was taken.
    pub maps: bool,
    /// Ask OpenStreetMap for the exact place of a photo that's opened. Off until asked for, like maps.
    pub exact_places: bool,
    /// Another Nominatim server than OpenStreetMap's own (only ever read: set by hand).
    pub place_server: Option<String>,
}

fn file() -> PathBuf {
    drivedeck_core::core::config_home().join("drivedeck-photos/settings.json")
}

pub fn load() -> Settings {
    from_json(
        std::fs::read_to_string(file())
            .ok()
            .as_deref()
            .unwrap_or("{}"),
    )
}

fn from_json(text: &str) -> Settings {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    Settings {
        glass_library: v
            .get("glass_library")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        maps: v.get("maps").and_then(Value::as_bool).unwrap_or(false),
        exact_places: v
            .get("exact_places")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        place_server: v
            .get("place_server")
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("https://"))
            .map(str::to_string),
    }
}

/// Saves, keeping any keys a newer version wrote.
pub fn save(s: &Settings) {
    let f = file();
    let mut v: Value = std::fs::read_to_string(&f)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    if !v.is_object() {
        v = json!({});
    }
    v["glass_library"] = json!(s.glass_library);
    v["maps"] = json!(s.maps);
    v["exact_places"] = json!(s.exact_places);
    if let Some(dir) = f.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = drivedeck_core::core::atomic_write(
        &f,
        serde_json::to_string_pretty(&v)
            .unwrap_or_default()
            .as_bytes(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_knows_and_survives_junk() {
        assert!(from_json(r#"{"glass_library": true, "later": 1}"#).glass_library);
        assert!(
            !from_json(r#"{"glass_library": true}"#).maps,
            "off until asked for"
        );
        assert!(from_json(r#"{"maps": true}"#).maps);
        assert!(
            !from_json(r#"{"maps": true}"#).exact_places,
            "its own switch"
        );
        let s = from_json(r#"{"exact_places": true, "place_server": "http://plain"}"#);
        assert!(s.exact_places && s.place_server.is_none(), "https only");
        assert_eq!(from_json("not json"), Settings::default());
        assert_eq!(
            from_json(r#"{"glass_library": "yes"}"#),
            Settings::default()
        );
    }
}
