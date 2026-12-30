// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! HDR videos that shine, where the desktop and the screen can do it. On Windows they can't yet:
//! `player` draws every video into the window.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{Shared, can, end, peak, place, start};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Shared, can, end, peak, place, start};
