// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Not there yet (docs/port-plan.md, stage 9).

/// There never is one.
pub enum Blur {}

impl Blur {
    pub fn new(_: &slint::Window) -> Option<Self> {
        None
    }

    pub fn works(&mut self) -> bool {
        match *self {}
    }

    pub fn set(&self, _: bool) {
        match *self {}
    }
}
