// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Not there yet (docs/port-plan.md, 6.1).

use std::path::PathBuf;

use super::Content;

/// There never is one.
pub enum Clipboard {}

impl Clipboard {
    pub fn new(_: &slint::Window) -> Option<Self> {
        None
    }

    pub fn tend(&mut self) {
        match *self {}
    }

    pub fn over(&self) -> bool {
        match *self {}
    }

    pub fn came(&mut self) -> Option<Vec<PathBuf>> {
        match *self {}
    }

    pub fn paste(&mut self) {
        match *self {}
    }

    pub fn copy(&mut self, _: Content) {
        match *self {}
    }
}
