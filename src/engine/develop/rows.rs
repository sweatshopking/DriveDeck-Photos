// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Work on a picture row by row, on all of the processor's cores.

/// How many threads are worth it.
fn cores() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// `f` with every row's number and its pixels.
pub fn each<T: Send>(px: &mut [T], w: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    if w == 0 || px.is_empty() {
        return;
    }
    let h = px.len() / w;
    // (a few rows at a time: some take longer than others)
    let share = h.div_ceil(cores() * 4).max(1);
    let next = std::sync::Mutex::new(px.chunks_mut(w * share).enumerate());
    let (f, next) = (&f, &next);
    std::thread::scope(|t| {
        for _ in 0..cores().min(h) {
            t.spawn(move || {
                loop {
                    let part = next.lock().unwrap_or_else(|e| e.into_inner()).next();
                    let Some((n, part)) = part else { return };
                    for (y, row) in part.chunks_exact_mut(w).enumerate() {
                        f(n * share + y, row);
                    }
                }
            });
        }
    });
}

/// A new picture, each row made by `f`.
pub fn made<T: Send + Clone + Default>(
    w: usize,
    h: usize,
    f: impl Fn(usize, &mut [T]) + Sync,
) -> Vec<T> {
    let mut out = vec![T::default(); w * h];
    each(&mut out, w, f);
    out
}
