//! 行の表示を、置き場所に従ってピクセルに描く。文字は `TextRaster` に任せる。

use crate::canvas::{Pixmap, Rgba};
use crate::layout::{FontRole, Layout, font_spec};
use crate::text::TextRaster;
use crate::view::{Freshness, Level, RowView};

/// タスクバーの明暗に合わせた色。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub text: Rgba,
    /// バーの溝（値の無い部分）。
    pub track: Rgba,
    /// 古い値・値が無い行の、文字とバーの濃さ（0 以上 1 以下）。
    pub dim: f32,
}

impl Theme {
    /// `dark` はタスクバーが暗い色か。
    pub fn for_taskbar(dark: bool) -> Theme {
        if dark {
            Theme { text: Rgba::rgb(255, 255, 255), track: Rgba { r: 255, g: 255, b: 255, a: 46 }, dim: 0.45 }
        } else {
            Theme { text: Rgba::rgb(26, 26, 26), track: Rgba { r: 0, g: 0, b: 0, a: 38 }, dim: 0.45 }
        }
    }
}

/// 使用率の段階の色（緑・黄・赤）。
pub fn level_color(level: Level) -> Rgba {
    match level {
        Level::Low => Rgba::rgb(0x43, 0xA0, 0x47),
        Level::Mid => Rgba::rgb(0xFB, 0xC0, 0x2D),
        Level::High => Rgba::rgb(0xE5, 0x39, 0x35),
    }
}

/// `rows` を `layout`（`rows` から計算したもの）に従って描く。
pub fn render(rows: &[RowView], layout: &Layout, theme: &Theme, dpi: u32, text: &mut dyn TextRaster) -> Pixmap {
    assert_eq!(rows.len(), layout.rows.len(), "layout must be computed from the same rows");
    let mut pixmap = Pixmap::new(layout.width, layout.height);
    let label_spec = font_spec(FontRole::Label, dpi);
    let number_spec = font_spec(FontRole::Number, dpi);
    for (row, place) in rows.iter().zip(&layout.rows) {
        let fade = if row.freshness == Freshness::Current { 1.0 } else { theme.dim };
        for (bar, rect) in row.bars.iter().zip(&place.bars) {
            let radius = rect.h as f32 / 2.0;
            pixmap.fill_round_rect(*rect, radius, theme.track);
            if let Some(fill) = bar.fill {
                let width = (fill.fraction * f64::from(rect.w)).round() as i32;
                // 0% でなければ、少なくとも丸い端の分は見せる。
                let width = if fill.fraction > 0.0 { width.max(rect.h) } else { width };
                let filled = crate::layout::Rect { w: width.min(rect.w), ..*rect };
                pixmap.fill_round_rect(filled, radius, level_color(fill.level).faded(fade));
            }
        }
        let color = theme.text.faded(fade);
        let label = text.render(layout.label_style.label(row.service), label_spec);
        let y = place.label.y + (place.label.h - label.height) / 2;
        pixmap.draw_mask(place.label.x, y, &label, color);
        let number = text.render(&row.number, number_spec);
        let x = place.number.right() - number.width;
        let y = place.number.y + (place.number.h - number.height) / 2;
        pixmap.draw_mask(x, y, &number, color);
    }
    pixmap
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Mask;
    use crate::layout::{FontSpec, Orientation, layout};
    use crate::poller::ServiceId;
    use crate::view::{Bar, Fill, WindowKind};

    /// 文字1つを幅 6・高さ 12 の塗りつぶしとみなす偽の文字。
    struct BlockText;

    impl TextRaster for BlockText {
        fn measure(&mut self, text: &str, _spec: FontSpec) -> (i32, i32) {
            (text.chars().count() as i32 * 6, 12)
        }

        fn render(&mut self, text: &str, spec: FontSpec) -> Mask {
            let (width, height) = self.measure(text, spec);
            Mask { width, height, coverage: vec![255; (width * height) as usize] }
        }
    }

    fn row(fraction: f64, level: Level, freshness: Freshness) -> RowView {
        RowView {
            service: ServiceId::Codex,
            bars: vec![
                Bar { kind: WindowKind::FiveHour, fill: Some(Fill { fraction, level }) },
                Bar { kind: WindowKind::Weekly, fill: None },
            ],
            number: "50%".to_string(),
            freshness,
        }
    }

    fn draw(rows: &[RowView], dark: bool) -> (Pixmap, Layout) {
        let mut text = BlockText;
        let mut measure = |s: &str, role: FontRole| text.measure(s, font_spec(role, 96));
        let layout = layout(Orientation::Vertical { width: 160 }, 96, rows, &mut measure).unwrap();
        (render(rows, &layout, &Theme::for_taskbar(dark), 96, &mut BlockText), layout)
    }

    fn bgra(color: Rgba) -> [u8; 4] {
        [color.b, color.g, color.r, color.a]
    }

    #[test]
    fn fill_uses_level_color_up_to_fraction() {
        let (pixmap, layout) = draw(&[row(0.5, Level::Mid, Freshness::Current)], true);
        assert_eq!((pixmap.width(), pixmap.height()), (layout.width, layout.height));
        let bar = layout.rows[0].bars[0];
        let middle_y = bar.y + bar.h / 2;
        assert_eq!(pixmap.pixel(bar.x + bar.w / 4, middle_y), Some(bgra(level_color(Level::Mid))));
        // 塗りの先は溝の色（半透明）。
        let past = pixmap.pixel(bar.x + bar.w * 3 / 4, middle_y).unwrap();
        assert_eq!(past[3], Theme::for_taskbar(true).track.a);
        // 値の無いバーは溝だけ。
        let empty = layout.rows[0].bars[1];
        assert_eq!(pixmap.pixel(empty.x + empty.w / 4, empty.y + empty.h / 2).unwrap()[3], 46);
        // 文字は白で描かれる。
        let label = layout.rows[0].label;
        assert_eq!(pixmap.pixel(label.x + 1, label.y + label.h / 2), Some([255, 255, 255, 255]));
    }

    #[test]
    fn stale_rows_are_faded() {
        let (current, layout) = draw(&[row(1.0, Level::High, Freshness::Current)], false);
        let (stale, _) = draw(&[row(1.0, Level::High, Freshness::Stale)], false);
        let bar = layout.rows[0].bars[0];
        let at = (bar.x + bar.w / 2, bar.y + bar.h / 2);
        assert_eq!(current.pixel(at.0, at.1).unwrap()[3], 255);
        assert!(stale.pixel(at.0, at.1).unwrap()[3] < 200);
        let label = layout.rows[0].label;
        let text_at = (label.x + 1, label.y + label.h / 2);
        assert!(stale.pixel(text_at.0, text_at.1).unwrap()[3] < current.pixel(text_at.0, text_at.1).unwrap()[3]);
    }

    #[test]
    fn tiny_fraction_still_shows() {
        let (pixmap, layout) = draw(&[row(0.001, Level::Low, Freshness::Current)], true);
        let bar = layout.rows[0].bars[0];
        assert_eq!(pixmap.pixel(bar.x + bar.h / 2, bar.y + bar.h / 2), Some(bgra(level_color(Level::Low))));
    }

    #[test]
    fn label_follows_the_layout_style() {
        let rows = [row(0.5, Level::Low, Freshness::Current)];
        let mut text = BlockText;
        let mut measure = |s: &str, role: FontRole| text.measure(s, font_spec(role, 96));
        let placed = layout(Orientation::Horizontal { height: 48 }, 96, &rows, &mut measure).unwrap();
        let pixmap = render(&rows, &placed, &Theme::for_taskbar(true), 96, &mut BlockText);
        // 偽の文字は1文字の幅が 6。「CDX」なら 18 で終わるが、「Codex」は 30 まで描かれる。
        let label = placed.rows[0].label;
        let y = label.y + label.h / 2;
        assert_eq!(pixmap.pixel(label.x + 27, y), Some([255, 255, 255, 255]));
        assert_eq!(pixmap.pixel(label.x + 31, y).unwrap()[3], 0);
    }

    #[test]
    #[should_panic]
    fn rows_must_match_layout() {
        let (_, layout) = draw(&[row(0.5, Level::Low, Freshness::Current)], true);
        render(&[], &layout, &Theme::for_taskbar(true), 96, &mut BlockText);
    }
}
