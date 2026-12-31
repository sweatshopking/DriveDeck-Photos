// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Windows itself knows of a photo that's only online: a small picture, and when it was taken. OneDrive's
//! program gets both from its server: the photo isn't fetched for them. (Where it was taken it doesn't say.)

use std::path::Path;

use chrono::NaiveDateTime;
use image::RgbaImage;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, ReleaseDC,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToFileTime;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Variant::PSTF_UTC;
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
};
use windows::core::{GUID, HSTRING};

pub enum Picture {
    Is(RgbaImage),
    /// It's on its way: to be asked for again in a moment.
    Soon,
    None,
}

/// WTS_E_EXTRACTIONPENDING.
const PENDING: u32 = 0x8004_B205;

fn ready() {
    thread_local! {
        // (for as long as the thread lives; where it's set up in another way already, that's fine too)
        static COM: () = {
            // SAFETY: only says how this thread uses COM
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        };
    }
    COM.with(|()| ());
}

/// About `size` pixels long.
pub fn picture(file: &Path, size: i32) -> Picture {
    ready();
    // SAFETY: a path that ends in a zero; what's given back is freed once, below
    let got = unsafe {
        let item: windows::core::Result<IShellItemImageFactory> =
            SHCreateItemFromParsingName(&HSTRING::from(file), None);
        item.and_then(|i| i.GetImage(SIZE { cx: size, cy: size }, SIIGBF_THUMBNAILONLY))
    };
    match got {
        Ok(bitmap) => {
            let img = pixels(bitmap);
            // SAFETY: it's ours, and nothing uses it any more
            let _ = unsafe { DeleteObject(bitmap.into()) };
            img.map_or(Picture::None, Picture::Is)
        }
        Err(e) if e.code().0 as u32 == PENDING => Picture::Soon,
        Err(_) => Picture::None,
    }
}

/// When it was taken, by the camera's clock. None: Windows doesn't know, or not yet.
pub fn taken(file: &Path) -> Option<NaiveDateTime> {
    const TAKEN: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x14b81da1_0135_4d31_96d9_6cbfc9671a99),
        pid: 36867,
    };
    ready();
    // SAFETY: a path that ends in a zero. (Asked like this, a file that isn't here is left alone: opening it would take
    // GPS_OPENSLOWITEM)
    let when = unsafe {
        let all: IPropertyStore =
            SHGetPropertyStoreFromParsingName(&HSTRING::from(file), None, GPS_DEFAULT).ok()?;
        PropVariantToFileTime(&all.GetValue(&TAKEN).ok()?, PSTF_UTC).ok()?
    };
    let since_1601 = i64::from(when.dwHighDateTime) << 32 | i64::from(when.dwLowDateTime);
    by_the_clock(since_1601, chrono::Local::now().offset().local_minus_utc())
}

/// OneDrive's program makes the camera's time into the world's with the offset of today, also for a photo from the
/// other half of the year. The same offset takes it back.
fn by_the_clock(since_1601: i64, offset: i32) -> Option<NaiveDateTime> {
    let seconds = since_1601 / 10_000_000 - 11_644_473_600 + i64::from(offset);
    let at = chrono::DateTime::from_timestamp(seconds, 0)?.naive_utc();
    // (nothing, or a camera whose clock was never set)
    (at.and_utc().timestamp() > 0).then_some(at)
}

fn pixels(bitmap: HBITMAP) -> Option<RgbaImage> {
    let mut about = BITMAP::default();
    // SAFETY: as much room as it says
    let known = unsafe {
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut about).cast()),
        )
    };
    let (w, h) = (about.bmWidth, about.bmHeight.abs());
    if known == 0 || !(1..=4096).contains(&w) || !(1..=4096).contains(&h) {
        return None;
    }
    let mut how = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // (from the top down)
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut all = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: `all` has room for as many rows of that width as are asked for
    let rows = unsafe {
        let screen = GetDC(None);
        let n = GetDIBits(
            screen,
            bitmap,
            0,
            h as u32,
            Some(all.as_mut_ptr().cast()),
            &mut how,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        n
    };
    if rows != h {
        return None;
    }
    // (blue comes first there; and a photo is never see-through, whatever the fourth byte says)
    for p in all.as_chunks_mut::<4>().0 {
        *p = [p[2], p[1], p[0], 255];
    }
    RgbaImage::from_raw(w as u32, h as u32, all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summer_photos_keep_their_hour_in_winter() {
        // (as OneDrive told it on a winter's day in central Europe, of a photo from 10:20:30 in July 2019)
        let told = (1_561_972_830 + 11_644_473_600) * 10_000_000;
        let at = by_the_clock(told, 3600).unwrap();
        assert_eq!(at.to_string(), "2019-07-01 10:20:30");
        assert_eq!(by_the_clock(0, 3600), None);
    }
}
