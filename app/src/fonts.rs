//! The fonts whose letters all have the same width, for the choice in the settings.

#[cfg(windows)]
pub fn monospaced() -> Vec<String> {
    use std::collections::BTreeSet;
    use windows_sys::Win32::{
        Foundation::LPARAM,
        Graphics::Gdi::{DEFAULT_CHARSET, EnumFontFamiliesExW, FIXED_PITCH, GetDC, LOGFONTW, RASTER_FONTTYPE, ReleaseDC, SYMBOL_CHARSET, TEXTMETRICW},
    };

    unsafe extern "system" fn note(font: *const LOGFONTW, _: *const TEXTMETRICW, kind: u32, found: LPARAM) -> i32 {
        // SAFETY: Windows passes a valid font, and `found` is the set below
        let (font, found) = unsafe { (&*font, &mut *(found as *mut BTreeSet<String>)) };
        let end = font.lfFaceName.iter().position(|c| *c == 0).unwrap_or(font.lfFaceName.len());
        let name = String::from_utf16_lossy(&font.lfFaceName[..end]);
        // WebView2 cannot show raster fonts. Names with @ are for vertical text.
        let usable = kind & RASTER_FONTTYPE as u32 == 0 && font.lfCharSet != SYMBOL_CHARSET && !name.starts_with('@');
        if usable && font.lfPitchAndFamily & 3 == FIXED_PITCH {
            found.insert(name);
        }
        1
    }

    let mut found = BTreeSet::new();
    let every = LOGFONTW { lfCharSet: DEFAULT_CHARSET, ..Default::default() };
    // SAFETY: the callback runs only during the call, while `every` and `found` are alive
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        EnumFontFamiliesExW(screen, &every, Some(note), &mut found as *mut BTreeSet<String> as LPARAM, 0);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
    found.into_iter().collect()
}

#[cfg(not(windows))]
pub fn monospaced() -> Vec<String> {
    Vec::new()
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn fonts_of_windows() {
        let fonts = super::monospaced();
        assert!(fonts.iter().any(|name| name == "Consolas"), "{fonts:?}");
        assert!(!fonts.iter().any(|name| name == "Arial" || name.starts_with('@')), "{fonts:?}");
    }
}
