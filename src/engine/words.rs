// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cuts what's typed into the pieces a language model knows, as SentencePiece does with a list of
//! the "BPE" kind: letters first, then the best two neighbours are joined, again and again.

use std::collections::HashMap;

pub struct Pieces {
    /// Each piece's number, and how good it is.
    known: HashMap<String, (i64, f32)>,
    /// For letters that aren't in the list: the pieces for each byte.
    bytes: [Option<i64>; 256],
}

/// A number as protobuf writes it.
fn number(b: &[u8], at: &mut usize) -> Option<u64> {
    let (mut v, mut shift) = (0u64, 0);
    loop {
        let c = *b.get(*at)?;
        *at += 1;
        v |= u64::from(c & 127) << shift;
        shift += 7;
        if c < 128 {
            return Some(v);
        }
        if shift > 63 {
            return None;
        }
    }
}

/// The next field: its number, and what's in it (nothing for plain numbers, which come second).
fn field<'a>(b: &'a [u8], at: &mut usize) -> Option<(u64, &'a [u8], u64)> {
    let key = number(b, at)?;
    let (mut value, mut long) = (0, 0usize);
    match key & 7 {
        0 => value = number(b, at)?,
        1 => long = 8,
        2 => long = usize::try_from(number(b, at)?).ok()?,
        5 => long = 4,
        _ => return None,
    }
    let part = b.get(*at..at.checked_add(long)?)?;
    *at += long;
    Some((key >> 3, part, value))
}

impl Pieces {
    /// From a `.model` file's bytes.
    pub fn new(file: &[u8]) -> Option<Self> {
        let mut known = HashMap::new();
        let mut bytes = [None; 256];
        let (mut at, mut id) = (0, 0i64);
        while at < file.len() {
            let (what, piece, _) = field(file, &mut at)?;
            if what != 1 {
                continue;
            }
            let (mut text, mut score, mut kind, mut p) = (None, 0f32, 1, 0);
            while p < piece.len() {
                match field(piece, &mut p)? {
                    (1, t, _) => text = Some(std::str::from_utf8(t).ok()?),
                    (2, s, _) => score = f32::from_le_bytes(s.try_into().ok()?),
                    (3, _, k) => kind = k,
                    _ => {}
                }
            }
            let text = text?;
            // (1: a usual one; 6: a byte, "<0x0A>")
            if kind == 1 {
                known.insert(text.to_string(), (id, score));
            } else if kind == 6
                && let Some(b) = text.get(3..5).and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                bytes[usize::from(b)] = Some(id);
            }
            id += 1;
        }
        (!known.is_empty()).then_some(Self { known, bytes })
    }

    pub fn cut(&self, text: &str) -> Vec<i64> {
        let text = text.replace(' ', "▁");
        let mut parts: Vec<&str> = text
            .char_indices()
            .map(|(i, c)| &text[i..i + c.len_utf8()])
            .collect();
        // (what's typed is short: looking through all of it each time is quick)
        loop {
            let joined = |i: usize| -> &str {
                let from = parts[i].as_ptr() as usize - text.as_ptr() as usize;
                &text[from..from + parts[i].len() + parts[i + 1].len()]
            };
            let mut best: Option<(usize, f32)> = None;
            for i in 0..parts.len().saturating_sub(1) {
                if let Some(&(_, score)) = self.known.get(joined(i))
                    && best.is_none_or(|b| score > b.1)
                {
                    best = Some((i, score));
                }
            }
            let Some((i, _)) = best else { break };
            parts[i] = joined(i);
            parts.remove(i + 1);
        }
        let mut out = Vec::new();
        for p in parts {
            match self.known.get(p) {
                Some(k) => out.push(k.0),
                None => out.extend(p.bytes().filter_map(|b| self.bytes[usize::from(b)])),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small list as the real file has it.
    fn list(pieces: &[(&str, f32, u8)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (t, s, k) in pieces {
            let mut p = vec![0x0a, t.len() as u8];
            p.extend(t.as_bytes());
            p.push(0x15);
            p.extend(s.to_le_bytes());
            p.extend([0x18, *k]);
            out.extend([0x0a, p.len() as u8]);
            out.extend(p);
        }
        out
    }

    #[test]
    fn joins_the_best_neighbours_first() {
        let p = Pieces::new(&list(&[
            ("<unk>", 0.0, 2),
            ("<0xC3>", 0.0, 6),
            ("<0xA9>", 0.0, 6),
            ("d", -9.0, 1),
            ("o", -9.0, 1),
            ("g", -9.0, 1),
            ("▁", -9.0, 1),
            ("og", -1.0, 1),
            ("do", -2.0, 1),
            ("dog", -3.0, 1),
            ("▁d", -4.0, 1),
        ]))
        .unwrap();
        assert_eq!(p.cut("dog"), [9]);
        assert_eq!(p.cut("do dog"), [8, 6, 9]);
        assert_eq!(
            p.cut("dé"),
            [3, 1, 2],
            "letters it doesn't know: their bytes"
        );
        assert!(p.cut("").is_empty());
        assert!(Pieces::new(b"\x0a\xff\xff").is_none() && Pieces::new(b"").is_none());
    }
}
