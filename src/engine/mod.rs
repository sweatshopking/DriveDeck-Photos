// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The parts taken from Fotema's engine (GPL-3.0-or-later, by David Bliss and others; each file
//! names its authors), without anything tied to GTK.

pub mod backdrop;
pub mod category;
pub mod colours;
pub mod content;
pub mod develop;
pub mod edit;
pub mod eraser;
pub mod faces;
pub mod fetch;
pub mod file_types;
pub mod heif;
pub mod hevc;
// (as Fotema wrote them, kept close to upstream: not held to this crate's lints)
#[allow(clippy::all)]
pub mod flatpak_path;
pub mod framing;
pub mod gps;
pub mod hdr;
pub mod iptc;
pub mod jxl;
pub mod lib_file;
pub mod lines;
pub mod marks_in;
pub mod metadata;
pub mod motion;
pub mod movie;
pub mod mpv;
#[cfg(windows)]
pub mod only_online;
pub mod pets;
pub mod place_in;
pub mod raw;
pub mod reading;
pub mod save;
pub mod sky;
pub mod strong;
mod texture;
#[allow(clippy::all)]
pub mod thumbnailify;
pub mod thumbs;
pub mod tried;
pub mod turning;
pub mod words;

/// A path as the libraries that are loaded want it: its own bytes, and on Windows as UTF-8.
pub(crate) fn c_path(p: &std::path::Path) -> Option<std::ffi::CString> {
    #[cfg(unix)]
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str());
    #[cfg(windows)]
    let bytes = p.to_str()?.as_bytes();
    std::ffi::CString::new(bytes).ok()
}

/// Reads a part of a file from wherever it is, whoever else reads it at the same time.
pub(crate) fn read_part(f: &std::fs::File, buf: &mut [u8], at: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::read_exact_at(f, buf, at);
    #[cfg(windows)]
    {
        let mut far = 0;
        while far < buf.len() {
            match std::os::windows::fs::FileExt::seek_read(f, &mut buf[far..], at + far as u64) {
                Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => far += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_part_of_a_file_is_read_whole_or_not_at_all() {
        let mut f = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut f, b"0123456789").unwrap();
        let mut b = [0; 4];
        super::read_part(&f, &mut b, 6).unwrap();
        assert_eq!(&b, b"6789");
        super::read_part(&f, &mut b, 1).unwrap();
        assert_eq!(&b, b"1234");
        let e = super::read_part(&f, &mut b, 7).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof);
    }
}
