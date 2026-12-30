// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Notices photos that come, change or go in the shown folders while the window is open. (Not on
//! Windows yet: there they show the next time Photos looks, when it opens.)

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::start;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::start;
