//! Drawing helpers shared by the app's windows: a 32-bit DIB that takes a
//! [`Canvas`] (shapes drawn in software, text drawn by GDI on top), fonts,
//! text, per-pixel-alpha (layered) windows, and the screen's work area.

use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS,
    DRAW_TEXT_FORMAT, DT_CALCRECT, DT_NOPREFIX, DT_RTLREADING, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, GetDC,
    GetLayout, GetMonitorInfoW, HBITMAP, HDC, HFONT, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::PCWSTR;

use crate::paint::{Canvas, Rgba};

/// The app's colors (the website's palette).
pub mod color {
    use crate::paint::Rgba;
    /// The dark navy of the bar and the Settings side panel.
    pub const NAVY: Rgba = Rgba::rgb(12, 18, 34);
    pub const NAVY_2: Rgba = Rgba::rgb(16, 24, 49);
    pub const ACCENT: Rgba = Rgba::rgb(0, 120, 212);
    pub const ACCENT_HOVER: Rgba = Rgba::rgb(0, 100, 190);
    pub const CYAN: Rgba = Rgba::rgb(0, 180, 255);
    pub const PAGE: Rgba = Rgba::rgb(244, 246, 251);
    pub const CARD: Rgba = Rgba::rgb(255, 255, 255);
    pub const LINE: Rgba = Rgba::rgb(227, 232, 242);
    pub const INK: Rgba = Rgba::rgb(18, 24, 38);
    pub const MUTED: Rgba = Rgba::rgb(91, 100, 120);
    pub const ON_DARK: Rgba = Rgba::rgb(238, 243, 251);
    pub const ON_DARK_MUTED: Rgba = Rgba::rgb(160, 174, 200);
    pub const GOOD: Rgba = Rgba::rgb(22, 163, 74);
    pub const BAD: Rgba = Rgba::rgb(220, 38, 38);
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A 32-bit top-down DIB section selected into its own memory DC.
pub struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub w: i32,
    pub h: i32,
}

impl Dib {
    pub fn new(w: i32, h: i32) -> Option<Dib> {
        let (w, h) = (w.max(1), h.max(1));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: a memory DC and a DIB we own; `bits` points into the DIB,
        // which lives as long as this value (deleted in Drop).
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let mut bits = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            if bits.is_null() {
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp.into());
            Some(Dib {
                dc,
                bmp,
                old,
                bits: bits as *mut u32,
                w,
                h,
            })
        }
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: the DIB holds w*h 32-bit pixels for as long as self lives.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    /// The canvas's pixels into the DIB (sizes must match; extra is cut).
    pub fn load(&mut self, c: &Canvas) {
        let n = self.pixels().len().min(c.px.len());
        self.pixels()[..n].copy_from_slice(&c.px[..n]);
    }

    /// The DIB's pixels back into `c` (after GDI drew on them).
    pub fn store(&mut self, c: &mut Canvas) {
        let n = self.pixels().len().min(c.px.len());
        c.px[..n].copy_from_slice(&self.pixels()[..n]);
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: our own DC and bitmap, the bitmap deselected first.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// A Segoe UI font `px` device pixels tall (or `face`).
pub fn font(px: i32, weight: i32, face: &str) -> HFONT {
    let face = wide(face);
    // SAFETY: `face` lives for the call; the caller owns the font.
    unsafe {
        CreateFontW(
            -px.max(6),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            PCWSTR(face.as_ptr()),
        )
    }
}

/// The icon font: Segoe Fluent Icons (Windows 11), else Segoe MDL2 Assets
/// (Windows 10). Both have the same code points for the glyphs used.
pub fn icon_font(px: i32) -> HFONT {
    if crate::win::ui::has_font("Segoe Fluent Icons") {
        font(px, 400, "Segoe Fluent Icons")
    } else {
        font(px, 400, "Segoe MDL2 Assets")
    }
}

/// Whether a font family is installed.
pub fn has_font(name: &str) -> bool {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Graphics::Gdi::{EnumFontFamiliesExW, LOGFONTW, TEXTMETRICW};
    unsafe extern "system" fn found(_: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, l: LPARAM) -> i32 {
        // SAFETY: `l` is the address of the bool below, alive for the call.
        unsafe { *(l.0 as *mut bool) = true };
        0
    }
    let mut lf = LOGFONTW {
        lfCharSet: DEFAULT_CHARSET,
        ..Default::default()
    };
    let w: Vec<u16> = name.encode_utf16().take(31).collect();
    lf.lfFaceName[..w.len()].copy_from_slice(&w);
    let mut yes = false;
    // SAFETY: a screen DC for the call; `yes` outlives it.
    unsafe {
        let dc = GetDC(None);
        EnumFontFamiliesExW(dc, &lf, Some(found), LPARAM(&mut yes as *mut bool as isize), 0);
        ReleaseDC(None, dc);
    }
    yes
}

/// `s` in `r` on `dc` with `font`, in `c`.
pub fn text(dc: HDC, font: HFONT, s: &str, r: RECT, c: Rgba, flags: DRAW_TEXT_FORMAT) {
    let mut t: Vec<u16> = s.encode_utf16().collect();
    if t.is_empty() {
        return; // an empty slice's pointer dangles, and DrawTextW reads it
    }
    let mut r = r;
    // On a mirrored window's DC the flag means the other direction.
    // SAFETY: a plain query of the DC.
    let mirrored = unsafe { GetLayout(dc) } & 1 /* LAYOUT_RTL */ == 1;
    let rtl = if crate::app::reads_right_to_left(s, crate::i18n::arabic()) != mirrored {
        DT_RTLREADING
    } else {
        DRAW_TEXT_FORMAT(0)
    };
    // SAFETY: a DC we draw on, `t` and `r` alive for the call.
    unsafe {
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(c.colorref()));
        DrawTextW(dc, &mut t, &mut r, flags | DT_NOPREFIX | rtl);
        SelectObject(dc, old);
    }
}

/// How tall `s` is with `font`, wrapped at word breaks in `width` pixels.
pub fn measure(font: HFONT, s: &str, width: i32) -> i32 {
    let mut t: Vec<u16> = s.encode_utf16().collect();
    if t.is_empty() {
        return 0;
    }
    let mut r = RECT {
        left: 0,
        top: 0,
        right: width.max(1),
        bottom: 0,
    };
    // SAFETY: a screen DC for the call.
    unsafe {
        let dc = GetDC(None);
        let old = SelectObject(dc, font.into());
        let rtl = if crate::app::reads_right_to_left(s, crate::i18n::arabic()) {
            DT_RTLREADING
        } else {
            DRAW_TEXT_FORMAT(0)
        };
        DrawTextW(dc, &mut t, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX | rtl);
        SelectObject(dc, old);
        ReleaseDC(None, dc);
    }
    r.bottom - r.top
}

/// How wide `s` is on one line with `font`.
pub fn width_of(font: HFONT, s: &str) -> i32 {
    let mut t: Vec<u16> = s.encode_utf16().collect();
    if t.is_empty() {
        return 0;
    }
    let mut r = RECT::default();
    // SAFETY: a screen DC for the call.
    unsafe {
        let dc = GetDC(None);
        let old = SelectObject(dc, font.into());
        DrawTextW(
            dc,
            &mut t,
            &mut r,
            DT_CALCRECT | DT_NOPREFIX | windows::Win32::Graphics::Gdi::DT_SINGLELINE,
        );
        SelectObject(dc, old);
        ReleaseDC(None, dc);
    }
    r.right - r.left
}

/// Shows a per-pixel-alpha window: the DIB's premultiplied pixels at (`x`,
/// `y`) on the screen.
pub fn update_layered(hwnd: HWND, dib: &Dib, x: i32, y: i32) {
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let at = POINT { x, y };
    let size = SIZE { cx: dib.w, cy: dib.h };
    let src = POINT::default();
    // SAFETY: our own layered window and DIB, every pointer alive for the call.
    unsafe {
        let _ = UpdateLayeredWindow(
            hwnd,
            None,
            Some(&at),
            Some(&size),
            Some(dib.dc()),
            Some(&src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
    }
}

/// The work area (left, top, right, bottom) of the screen nearest (`x`, `y`).
pub fn work_area_at(x: i32, y: i32) -> [i32; 4] {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain queries with a sized out struct.
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(m, &mut info);
    }
    let w = info.rcWork;
    [w.left, w.top, w.right, w.bottom]
}

/// Wraps at words: for multi-line text in `text`.
pub const WRAP: DRAW_TEXT_FORMAT = DT_WORDBREAK;
