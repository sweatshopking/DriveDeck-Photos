// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! HDR photos that shine, where the desktop and the screen can do it. On Windows they can't yet: the
//! ordinary photo stays, as on any other screen.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{Layer, Sheet, changed, end, layer, meaning, place, put, room, wide};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Sheet, changed, end, place, put, room, wide};

/// Where the photo is, and the part of it that's seen, in the window's own measure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub photo: [f32; 4],
    pub seen: [f32; 4],
}

/// The part of a `w` x `h` buffer that's seen (never outside it: the desktop would end the app for
/// that), and where on the window and how big.
pub fn cut(p: &Place, w: u32, h: u32) -> Option<([f64; 4], [i32; 4])> {
    let [px, py, pw, ph] = p.photo.map(f64::from);
    let [x, y, sw, sh] = p.seen.map(|v| f64::from(v.round()));
    let fine = [px, py, pw, ph, x, y, sw, sh].iter().all(|v| v.is_finite());
    if !fine || pw < 1.0 || ph < 1.0 || sw < 1.0 || sh < 1.0 || sw > 32_768.0 || sh > 32_768.0 {
        return None;
    }
    // (whole 256ths, as they're sent)
    let part = |at: f64, long: f64, from: f64, all: f64, size: u32| {
        let size = f64::from(size);
        let a = ((at - from) / all * size * 256.0).floor() / 256.0;
        let b = ((at + long - from) / all * size * 256.0).floor() / 256.0;
        let a = a.clamp(0.0, size - 1.0);
        (a, b.clamp(a + 1.0, size) - a)
    };
    let (a, aw) = part(x, sw, px, pw, w);
    let (b, bh) = part(y, sh, py, ph, h);
    Some(([a, b, aw, bh], [x as i32, y as i32, sw as i32, sh as i32]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_asks_for_more_than_there_is() {
        let whole = Place {
            photo: [100.0, 50.0, 800.0, 600.0],
            seen: [100.0, 50.0, 800.0, 600.0],
        };
        let (from, to) = cut(&whole, 1600, 1200).unwrap();
        assert_eq!(from, [0.0, 0.0, 1600.0, 1200.0]);
        assert_eq!(to, [100, 50, 800, 600]);
        // zoomed in twice, the left half of it seen
        let near = Place {
            photo: [0.0, 0.0, 1600.0, 1200.0],
            seen: [0.0, 0.0, 800.0, 1200.0],
        };
        assert_eq!(cut(&near, 1600, 1200).unwrap().0, [0.0, 0.0, 800.0, 1200.0]);
        // anything at all: inside, and at least a pixel
        let odd = [-3000.0, -7.3, -0.4, 0.0, 0.6, 1.0, 13.7, 999.9, 5000.1];
        for x in odd {
            for w in odd {
                for (bw, bh) in [(1, 1), (3, 2), (2560, 1440)] {
                    let p = Place {
                        photo: [x, x, w, w * 0.7],
                        seen: [w, x, 700.0, 500.4],
                    };
                    if let Some(([a, b, c, d], to)) = cut(&p, bw, bh) {
                        assert!(a >= 0.0 && b >= 0.0 && c >= 1.0 && d >= 1.0);
                        assert!(a + c <= f64::from(bw) && b + d <= f64::from(bh), "{p:?}");
                        assert!(to[2] > 0 && to[3] > 0);
                    }
                }
            }
        }
        let bad = Place {
            photo: [f32::NAN; 4],
            ..whole
        };
        assert!(cut(&bad, 10, 10).is_none());
    }
}
