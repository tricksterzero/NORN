//! GDI で文字を描き、濃さの並び（`Mask`）にする。
//! 黒の上に白で描き、明るさを濃さとして使う（色は重ねるときに付ける）。

use std::collections::HashMap;

use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, FF_DONTCARE, FONT_QUALITY, GdiFlush, GetTextExtentPoint32W, GetTextFaceW, HDC, HFONT, OUT_TT_PRECIS,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
};
use windows::core::PCWSTR;

use crate::canvas::Mask;
use crate::layout::FontSpec;

/// Windows 11 の UI の書体。入っていなければ `FALLBACK_FACE` を使う。
const PREFERRED_FACE: &str = "Segoe UI Variable Text";
const FALLBACK_FACE: &str = "Segoe UI";

/// 文字のなめらかにし方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Smoothing {
    /// ClearType で描き、赤・緑・青の濃さを平均する（色のにじみは残さない）。
    ClearTypeAveraged,
    /// グレースケールで描く。
    Grayscale,
}

/// 文字の大きさを測り、濃さの並びに描く。
pub trait TextRaster {
    fn measure(&mut self, text: &str, spec: FontSpec) -> (i32, i32);
    fn render(&mut self, text: &str, spec: FontSpec) -> Mask;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// GDI の DC とフォントを持つ。作ったスレッドで使う。
pub struct GdiText {
    dc: HDC,
    face: &'static str,
    smoothing: Smoothing,
    fonts: HashMap<FontSpec, HFONT>,
}

impl GdiText {
    pub fn new(smoothing: Smoothing) -> Result<GdiText, String> {
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return Err(format!("CreateCompatibleDC: {}", windows::core::Error::from_thread()));
        }
        let mut text = GdiText { dc, face: FALLBACK_FACE, smoothing, fonts: HashMap::new() };
        text.face = text.pick_face();
        Ok(text)
    }

    pub fn face(&self) -> &'static str {
        self.face
    }

    fn quality(&self) -> FONT_QUALITY {
        match self.smoothing {
            Smoothing::ClearTypeAveraged => CLEARTYPE_QUALITY,
            Smoothing::Grayscale => ANTIALIASED_QUALITY,
        }
    }

    fn create_font(&self, face: &str, spec: FontSpec) -> HFONT {
        let face = wide(face);
        unsafe {
            CreateFontW(
                -spec.px,
                0,
                0,
                0,
                spec.weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_TT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                self.quality(),
                u32::from(DEFAULT_PITCH.0) | u32::from(FF_DONTCARE.0),
                PCWSTR(face.as_ptr()),
            )
        }
    }

    /// `PREFERRED_FACE` を頼んで、GDI が実際に選んだ書体がそれなら使う。
    fn pick_face(&self) -> &'static str {
        let font = self.create_font(PREFERRED_FACE, FontSpec { px: 12, weight: 400 });
        if font.is_invalid() {
            return FALLBACK_FACE;
        }
        let mut name = [0u16; 64];
        let picked = unsafe {
            let old = SelectObject(self.dc, font.into());
            let length = GetTextFaceW(self.dc, Some(&mut name));
            SelectObject(self.dc, old);
            let _ = DeleteObject(font.into());
            length
        };
        let picked = String::from_utf16_lossy(&name[..(picked.max(1) as usize - 1).min(name.len())]);
        if picked.eq_ignore_ascii_case(PREFERRED_FACE) { PREFERRED_FACE } else { FALLBACK_FACE }
    }

    fn font(&mut self, spec: FontSpec) -> HFONT {
        if let Some(&font) = self.fonts.get(&spec) {
            return font;
        }
        let font = self.create_font(self.face, spec);
        self.fonts.insert(spec, font);
        font
    }
}

impl TextRaster for GdiText {
    fn measure(&mut self, text: &str, spec: FontSpec) -> (i32, i32) {
        let font = self.font(spec);
        let chars: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        unsafe {
            let old = SelectObject(self.dc, font.into());
            let _ = GetTextExtentPoint32W(self.dc, &chars, &mut size);
            SelectObject(self.dc, old);
        }
        (size.cx, size.cy)
    }

    fn render(&mut self, text: &str, spec: FontSpec) -> Mask {
        let (width, height) = self.measure(text, spec);
        let empty = Mask { width: 0, height: 0, coverage: Vec::new() };
        if width <= 0 || height <= 0 {
            return empty;
        }
        let font = self.font(spec);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // 負の高さで、上の行から並ぶ。
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = (unsafe { CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) }) else {
            return empty;
        };
        if bits.is_null() {
            let _ = unsafe { DeleteObject(bitmap.into()) };
            return empty;
        }
        let length = width as usize * height as usize * 4;
        let chars: Vec<u16> = text.encode_utf16().collect();
        let coverage = unsafe {
            std::ptr::write_bytes(bits as *mut u8, 0, length);
            let old_bitmap = SelectObject(self.dc, bitmap.into());
            let old_font = SelectObject(self.dc, font.into());
            SetTextColor(self.dc, COLORREF(0x00FF_FFFF));
            SetBkMode(self.dc, TRANSPARENT);
            let _ = TextOutW(self.dc, 0, 0, &chars);
            let _ = GdiFlush();
            let pixels = std::slice::from_raw_parts(bits as *const u8, length);
            let coverage: Vec<u8> = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| match self.smoothing {
                    Smoothing::ClearTypeAveraged => {
                        ((u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2]) + 1) / 3) as u8
                    }
                    Smoothing::Grayscale => p[1],
                })
                .collect();
            SelectObject(self.dc, old_font);
            SelectObject(self.dc, old_bitmap);
            let _ = DeleteObject(bitmap.into());
            coverage
        };
        Mask { width, height, coverage }
    }
}

impl Drop for GdiText {
    fn drop(&mut self) {
        unsafe {
            for font in self.fonts.values() {
                let _ = DeleteObject((*font).into());
            }
            let _ = DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui_lock::lock_gui_resource_tests;
    use windows::Win32::System::Threading::{GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources};

    const SPEC: FontSpec = FontSpec { px: 12, weight: 400 };

    fn gdi_objects() -> u32 {
        unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) }
    }

    #[test]
    fn measures_and_renders_text() {
        let _guard = lock_gui_resource_tests();
        for smoothing in [Smoothing::ClearTypeAveraged, Smoothing::Grayscale] {
            let mut text = GdiText::new(smoothing).unwrap();
            let (w, h) = text.measure("CLD", SPEC);
            assert!((10..=40).contains(&w) && (10..=24).contains(&h), "{w}x{h}");
            assert!(text.measure("999/999", SPEC).0 > text.measure("99%", SPEC).0);
            let mask = text.render("CLD", SPEC);
            assert_eq!((mask.width, mask.height), (w, h));
            assert_eq!(mask.coverage.len(), (w * h) as usize);
            assert!(mask.coverage.contains(&255) || mask.coverage.iter().any(|&v| v > 200));
            assert!(mask.coverage.contains(&0));
            assert_eq!(text.render("", SPEC).coverage.len(), 0);
        }
    }

    #[test]
    fn rendering_does_not_leak_gdi_objects() {
        let _guard = lock_gui_resource_tests();
        // 初めて GDI を使うときに増える分を数えないように、先に一度作って壊す。
        GdiText::new(Smoothing::ClearTypeAveraged).unwrap().render("0", SPEC);
        let before = gdi_objects();
        {
            let mut text = GdiText::new(Smoothing::ClearTypeAveraged).unwrap();
            for i in 0..200 {
                text.render(&format!("{i}%"), FontSpec { px: 12 + i % 3, weight: 400 });
            }
            // フォントは大きさごとに1つだけ持つ。
            assert_eq!(text.fonts.len(), 3);
        }
        assert_eq!(gdi_objects(), before);
    }
}
