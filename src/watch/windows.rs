// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Not there yet (docs/port-plan.md, 3.6).

use crate::storage::sources::Source;

pub fn start(_: &[Source], _: impl Fn() -> bool + Send + 'static) {}
