// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The blur behind the window, where the desktop can do it. On Windows it isn't there yet: the window
//! stays solid, and the photos' own light stands in for the glass.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::Blur;
#[cfg(target_os = "linux")]
pub(crate) use linux::surface_of;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Blur;
