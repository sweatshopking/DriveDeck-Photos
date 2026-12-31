// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Not there yet (docs/port-plan.md, stage 9).

use super::Place;
use crate::app::PhotosWindow;
use crate::engine::hdr::Light;

/// There never is one.
pub enum Sheet {}

impl Sheet {
    pub fn of(_: &Light) -> Option<Sheet> {
        None
    }
}

/// How many times brighter than white the window's screen goes. None: no HDR here.
pub fn room(_: &PhotosWindow) -> Option<f32> {
    None
}

pub fn wide(_: &PhotosWindow) -> bool {
    false
}

pub fn changed(_: &PhotosWindow) -> bool {
    false
}

pub fn put(_: &PhotosWindow, sheet: &Sheet) -> bool {
    match *sheet {}
}

pub fn place(_: Option<Place>, _: bool) {}

pub fn end() {}
