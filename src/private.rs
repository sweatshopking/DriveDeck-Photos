// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The private place's password. It keeps photos out of sight in Photos; the files themselves
//! stay as they are, which the window says before a password is chosen. What's kept can't be
//! turned back into the password (PBKDF2 with HMAC-SHA-256, a salt of its own).

use sha2::{Digest, Sha256};

/// How often it's gone round, so that guessing is slow. Kept with each password: it can go up.
const ROUNDS: u32 = 300_000;
/// Shorter ones aren't taken.
pub const LEAST: usize = 4;

/// What's kept of a password.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub salt: Vec<u8>,
    pub rounds: u32,
    pub sum: Vec<u8>,
}

impl Kept {
    /// Slow on purpose: not for the window's thread.
    pub fn new(password: &str) -> std::io::Result<Self> {
        use std::io::Read;
        let mut salt = vec![0; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut salt)?;
        Ok(Kept {
            sum: stretch(password.as_bytes(), &salt, ROUNDS).to_vec(),
            rounds: ROUNDS,
            salt,
        })
    }

    pub fn is(&self, password: &str) -> bool {
        // (a damaged note opens nothing)
        if self.sum.len() != 32 || self.rounds == 0 {
            return false;
        }
        let sum = stretch(password.as_bytes(), &self.salt, self.rounds);
        // (all of it is compared, wherever the first difference is)
        sum.iter()
            .zip(&self.sum)
            .fold(0, |all, (a, b)| all | (a ^ b))
            == 0
    }
}

/// PBKDF2-HMAC-SHA-256, its first 32 bytes.
fn stretch(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut key = [0u8; 64];
    if password.len() > 64 {
        key[..32].copy_from_slice(&Sha256::digest(password));
    } else {
        key[..password.len()].copy_from_slice(password);
    }
    let start = |with: u8| Sha256::new_with_prefix(key.map(|b| b ^ with));
    let (inner, outer) = (start(0x36), start(0x5c));
    let hmac = |parts: &[&[u8]]| -> [u8; 32] {
        let mut i = inner.clone();
        parts.iter().for_each(|p| i.update(p));
        let mut o = outer.clone();
        o.update(i.finalize());
        o.finalize().into()
    };
    let mut last = hmac(&[salt, &1u32.to_be_bytes()]);
    let mut out = last;
    for _ in 1..rounds {
        last = hmac(&[&last]);
        out.iter_mut().zip(last).for_each(|(o, l)| *o ^= l);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretches_as_the_standard_does() {
        let hex = |b: [u8; 32]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(
            hex(stretch(b"password", b"salt", 1)),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
        assert_eq!(
            hex(stretch(b"password", b"salt", 4096)),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
        );
    }

    #[test]
    fn only_the_password_opens() {
        let k = Kept::new("Schildkröte 7").unwrap();
        assert!(k.is("Schildkröte 7"));
        assert!(!k.is("schildkröte 7") && !k.is(""));
        assert_ne!(k.salt, Kept::new("x").unwrap().salt);
        let broken = Kept {
            sum: Vec::new(),
            ..k
        };
        assert!(!broken.is(""));
    }
}
