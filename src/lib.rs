// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! DriveDeck Photos' engine: storage services, the library and what is read from each picture.

pub mod app;
pub mod blur;
pub mod bright;
pub mod changes;
pub mod clipboard;
mod clipboard_x;
pub mod content;
pub mod copies;
pub mod desktop;
pub mod editor;
pub mod engine;
pub mod glance;
pub mod glass;
pub mod history;
pub mod layout;
pub mod library;
pub mod looker;
pub mod lookup;
pub mod map;
pub mod memories;
pub mod need;
pub mod online;
pub mod people;
pub mod places;
pub mod player;
pub mod print;
pub mod private;
pub mod reading;
pub mod receipt;
pub mod report;
pub mod results;
pub mod search;
pub mod settings;
pub mod share;
pub mod shine;
#[cfg(feature = "shots")]
pub mod shot;
pub mod storage;
pub mod together;
pub mod update;
pub mod watch;
pub mod words;
pub mod world;
