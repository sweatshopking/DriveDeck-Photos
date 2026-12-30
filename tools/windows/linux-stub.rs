// SPDX-License-Identifier: GPL-3.0-or-later
//! Stands in for a Linux C compiler, for `ar` and for pkg-config, so that `cargo clippy --target x86_64-unknown-linux-gnu` gets to
//! the Rust code on a PC that has none of them: C files become empty ones, and every library is there. Nothing made with it runs.
//! (tools/windows/linux-check.sh; tools/windows/setup.sh compiles it.)
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.iter().any(|x| x == "--modversion") {
        println!("99.0.0");
    }
    for (i, x) in a.iter().enumerate() {
        let named = ["-o", "-Fo", "/Fo"].iter().find_map(|p| x.strip_prefix(p));
        let to = match named {
            Some("") => a.get(i + 1).cloned(),
            Some(rest) => Some(rest.to_string()),
            None => x.ends_with(".a").then(|| x.clone()),
        };
        if let Some(to) = to {
            std::fs::write(to, b"!<arch>\n").unwrap();
        }
    }
}
