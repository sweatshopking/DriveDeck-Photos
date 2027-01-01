// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The parts taken from Fotema's engine (GPL-3.0-or-later, by David Bliss and others; each file
//! names its authors), without anything tied to GTK.

pub mod backdrop;
pub mod category;
pub mod colours;
pub mod content;
pub mod edit;
pub mod eraser;
pub mod faces;
pub mod fetch;
pub mod file_types;
pub mod heif;
// (as Fotema wrote them, kept close to upstream: not held to this crate's lints)
#[allow(clippy::all)]
pub mod flatpak_path;
pub mod framing;
pub mod gps;
pub mod hdr;
pub mod iptc;
pub mod lines;
pub mod metadata;
pub mod motion;
pub mod movie;
pub mod mpv;
pub mod pets;
pub mod place_in;
pub mod raw;
pub mod reading;
pub mod save;
pub mod sky;
pub mod strong;
mod texture;
#[allow(clippy::all)]
pub mod thumbnailify;
pub mod thumbs;
pub mod tried;
pub mod turning;
pub mod words;
