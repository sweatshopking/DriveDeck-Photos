// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Not there yet (docs/port-plan.md, stage 9).

use std::path::PathBuf;
use std::sync::Arc;

use crate::app::PhotosWindow;
use crate::bright::Place;
use crate::engine::mpv::Mpv;

/// There never is one.
pub enum Shared {}

impl Shared {
    pub fn size(&self, _: u32, _: u32) {
        match *self {}
    }

    pub fn hdr(&self, _: bool) {
        match *self {}
    }

    pub fn stop(&self) {
        match *self {}
    }
}

pub fn can(_: &PhotosWindow) -> bool {
    false
}

pub fn start(
    _: &PhotosWindow,
    _: Arc<Mpv>,
    _: PathBuf,
    _: impl Fn(bool) + Send + 'static,
    _: impl FnOnce() + Send + 'static,
) -> Option<Arc<Shared>> {
    None
}

pub fn peak(_: &PhotosWindow, shared: &Shared, _: f64) {
    match *shared {}
}

pub fn place(_: Option<Place>, _: f32) -> bool {
    false
}

pub fn end() {}
