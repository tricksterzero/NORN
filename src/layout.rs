//! 行・タイルの置き場所の計算。I/O をせず、文字の大きさは引数の関数で測る。
//! 寸法は 96 DPI での値を決めておき、表示先の DPI で換算する。

use crate::view::{LabelStyle, RowView, widest_number};

/// 文字の大きさ（96 DPI でのピクセル）。
const FONT_PX: i32 = 12;
/// ラベルの文字の太さ（GDI の値）。
const LABEL_WEIGHT: i32 = 600;
/// 数字の文字の太さ（GDI の値）。
const NUMBER_WEIGHT: i32 = 400;

/// バーの太さ・2本のバーの間（96 DPI）。
const BAR_THICKNESS: i32 = 4;
const BAR_GAP: i32 = 2;

/// 縦置きの寸法（96 DPI）。
const V_PAD_X: i32 = 6;
const V_PAD_Y: i32 = 3;
const V_ROW_HEIGHT: i32 = 20;
const V_COLUMN_GAP: i32 = 6;
const V_MIN_BAR_WIDTH: i32 = 24;

/// 横置きの寸法（96 DPI）。
const H_PAD_X: i32 = 6;
const H_TILE_GAP: i32 = 10;
const H_TEXT_BAR_GAP: i32 = 3;
const H_LABEL_NUMBER_GAP: i32 = 6;
const H_MIN_TILE_WIDTH: i32 = 52;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
}

/// タスクバーの向きと、向きに直交する辺の長さ（ピクセル）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    /// 縦置き。`width` はタスクバーの幅。
    Vertical { width: i32 },
    /// 横置き。`height` はタスクバーの高さ。
    Horizontal { height: i32 },
}

impl Orientation {
    /// この向きで使うラベルの形。横置きは幅に余裕があるので長い形にする。
    pub fn label_style(self) -> LabelStyle {
        match self {
            Orientation::Vertical { .. } => LabelStyle::Short,
            Orientation::Horizontal { .. } => LabelStyle::Long,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontRole {
    Label,
    Number,
}

/// GDI のフォントの指定（`px` は文字の高さのピクセル、`weight` は太さ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontSpec {
    pub px: i32,
    pub weight: i32,
}

/// 96 DPI での長さ `value`（0 以上）を `dpi` で換算する（四捨五入。正の値は 1 未満にしない）。
pub fn scale(value: i32, dpi: u32) -> i32 {
    assert!(value >= 0, "value must not be negative: {value}");
    assert!(dpi > 0, "dpi must be positive");
    let scaled = ((i64::from(value) * i64::from(dpi) + 48) / 96) as i32;
    if value > 0 { scaled.max(1) } else { 0 }
}

pub fn font_spec(role: FontRole, dpi: u32) -> FontSpec {
    let weight = match role {
        FontRole::Label => LABEL_WEIGHT,
        FontRole::Number => NUMBER_WEIGHT,
    };
    FontSpec { px: scale(FONT_PX, dpi), weight }
}

/// 1行・1タイルの置き場所。`label`・`number` は文字を置く枠（ラベルは左寄せ、数字は右寄せ、どちらも上下の中央）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowLayout {
    pub label: Rect,
    pub number: Rect,
    pub bars: Vec<Rect>,
}

/// 全体の大きさと、`rows` と同じ順の行・タイルの置き場所。`label_style` は幅を測ったラベルの形。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub width: i32,
    pub height: i32,
    pub label_style: LabelStyle,
    pub rows: Vec<RowLayout>,
}

/// 文字の幅と高さを測る関数。
pub type Measure<'a> = dyn FnMut(&str, FontRole) -> (i32, i32) + 'a;

/// 帯 `(y, h)` の中で、`count` 本（1か2）のバーを上下の中央に並べる。
fn stack_bars(x: i32, w: i32, y: i32, h: i32, count: usize, dpi: u32) -> Vec<Rect> {
    let thickness = scale(BAR_THICKNESS, dpi);
    let gap = scale(BAR_GAP, dpi);
    let count = count as i32;
    let total = count * thickness + (count - 1).max(0) * gap;
    let top = y + (h - total) / 2;
    (0..count).map(|i| Rect { x, y: top + i * (thickness + gap), w, h: thickness }).collect()
}

/// 行の並びの置き場所。行が無いとき、入りきらないとき（バーの幅・タイルの高さが足りない）は `None`。
pub fn layout(orientation: Orientation, dpi: u32, rows: &[RowView], measure: &mut Measure<'_>) -> Option<Layout> {
    if rows.is_empty() {
        return None;
    }
    let label_style = orientation.label_style();
    let (label_w, label_h) = label_style
        .all()
        .iter()
        .map(|label| measure(label, FontRole::Label))
        .fold((0, 0), |(w, h), (lw, lh)| (w.max(lw), h.max(lh)));
    let (number_w, number_h) = measure(&widest_number(), FontRole::Number);
    let text_h = label_h.max(number_h);
    let placed = match orientation {
        Orientation::Vertical { width } => vertical(width, dpi, rows, label_w, number_w, text_h),
        Orientation::Horizontal { height } => horizontal(height, dpi, rows, label_w, number_w, text_h),
    };
    placed.map(|(width, height, rows)| Layout { width, height, label_style, rows })
}

/// 全体の幅・高さと、行の置き場所。
type Placed = (i32, i32, Vec<RowLayout>);

fn vertical(width: i32, dpi: u32, rows: &[RowView], label_w: i32, number_w: i32, text_h: i32) -> Option<Placed> {
    let pad_x = scale(V_PAD_X, dpi);
    let pad_y = scale(V_PAD_Y, dpi);
    let gap = scale(V_COLUMN_GAP, dpi);
    let row_h = scale(V_ROW_HEIGHT, dpi).max(text_h);
    let bar_x = pad_x + label_w + gap;
    let number_x = width - pad_x - number_w;
    let bar_w = number_x - gap - bar_x;
    if bar_w < scale(V_MIN_BAR_WIDTH, dpi) {
        return None;
    }
    let placed = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let y = pad_y + i as i32 * row_h;
            RowLayout {
                label: Rect { x: pad_x, y, w: label_w, h: row_h },
                number: Rect { x: number_x, y, w: number_w, h: row_h },
                bars: stack_bars(bar_x, bar_w, y, row_h, row.bars.len(), dpi),
            }
        })
        .collect();
    Some((width, 2 * pad_y + rows.len() as i32 * row_h, placed))
}

fn horizontal(height: i32, dpi: u32, rows: &[RowView], label_w: i32, number_w: i32, text_h: i32) -> Option<Placed> {
    let pad_x = scale(H_PAD_X, dpi);
    let tile_gap = scale(H_TILE_GAP, dpi);
    let text_bar_gap = scale(H_TEXT_BAR_GAP, dpi);
    // バーの帯は、1本のタイルも2本分の高さを取り、タイルの間で上下をそろえる。
    let band_h = 2 * scale(BAR_THICKNESS, dpi) + scale(BAR_GAP, dpi);
    let content_h = text_h + text_bar_gap + band_h;
    if content_h > height {
        return None;
    }
    let top = (height - content_h) / 2;
    let tile_w = (label_w + scale(H_LABEL_NUMBER_GAP, dpi) + number_w).max(scale(H_MIN_TILE_WIDTH, dpi));
    let count = rows.len() as i32;
    let placed = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let x = pad_x + i as i32 * (tile_w + tile_gap);
            RowLayout {
                label: Rect { x, y: top, w: label_w, h: text_h },
                number: Rect { x: x + tile_w - number_w, y: top, w: number_w, h: text_h },
                bars: stack_bars(x, tile_w, top + text_h + text_bar_gap, band_h, row.bars.len(), dpi),
            }
        })
        .collect();
    Some((2 * pad_x + count * tile_w + (count - 1) * tile_gap, height, placed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poller::ServiceId;
    use crate::view::{Bar, Freshness, WindowKind};

    /// 文字1つを幅 `px * 0.6`、高さ `px * 1.33` とみなす偽の測り方。
    fn fake_measure(dpi: u32) -> impl FnMut(&str, FontRole) -> (i32, i32) {
        move |text, role| {
            let px = font_spec(role, dpi).px;
            (text.chars().count() as i32 * px * 6 / 10, px * 133 / 100)
        }
    }

    fn rows(bar_counts: &[usize]) -> Vec<RowView> {
        bar_counts
            .iter()
            .map(|&count| RowView {
                service: ServiceId::Claude,
                bars: vec![Bar { kind: WindowKind::FiveHour, fill: None }; count],
                number: "1%".to_string(),
                freshness: Freshness::Current,
            })
            .collect()
    }

    fn run(orientation: Orientation, dpi: u32, counts: &[usize]) -> Option<Layout> {
        layout(orientation, dpi, &rows(counts), &mut fake_measure(dpi))
    }

    fn inside(rect: &Rect, layout: &Layout) -> bool {
        rect.x >= 0 && rect.y >= 0 && rect.right() <= layout.width && rect.bottom() <= layout.height
    }

    #[test]
    fn scale_rounds_and_keeps_positive_lengths() {
        assert_eq!(scale(12, 96), 12);
        assert_eq!(scale(12, 120), 15);
        assert_eq!(scale(5, 144), 8); // 7.5 は 8 に
        assert_eq!(scale(12, 192), 24);
        assert_eq!(scale(1, 1), 1);
        assert_eq!(scale(0, 192), 0);
    }

    #[test]
    #[should_panic]
    fn scale_rejects_negative() {
        scale(-1, 96);
    }

    #[test]
    #[should_panic]
    fn scale_rejects_zero_dpi() {
        scale(1, 0);
    }

    #[test]
    fn vertical_rows_fit_and_do_not_overlap() {
        for dpi in [96, 120, 144, 192] {
            let width = scale(160, dpi);
            let layout = run(Orientation::Vertical { width }, dpi, &[2, 1, 2]).unwrap();
            assert_eq!(layout.width, width);
            assert_eq!(layout.rows.len(), 3);
            for (i, row) in layout.rows.iter().enumerate() {
                assert!(inside(&row.label, &layout) && inside(&row.number, &layout), "{dpi} {i}");
                assert!(row.label.right() < row.bars[0].x, "{dpi} {i}");
                assert!(row.bars[0].right() < row.number.x, "{dpi} {i}");
                for bar in &row.bars {
                    assert!(inside(bar, &layout) && bar.y >= row.label.y && bar.bottom() <= row.label.bottom());
                }
                if row.bars.len() == 2 {
                    assert!(row.bars[0].bottom() < row.bars[1].y);
                }
            }
            // 行は重ならず、同じ列はそろう。
            assert_eq!(layout.rows[0].label.bottom(), layout.rows[1].label.y);
            assert_eq!(layout.rows[0].number.x, layout.rows[2].number.x);
            assert_eq!(layout.rows[0].bars[0].w, layout.rows[1].bars[0].w);
        }
    }

    #[test]
    fn vertical_scales_with_dpi() {
        let at_96 = run(Orientation::Vertical { width: 160 }, 96, &[2, 2]).unwrap();
        let at_192 = run(Orientation::Vertical { width: 320 }, 192, &[2, 2]).unwrap();
        assert_eq!(at_192.height, at_96.height * 2);
        assert_eq!(at_192.rows[1].bars[1].h, at_96.rows[1].bars[1].h * 2);
    }

    #[test]
    fn too_narrow_or_empty_is_none() {
        assert_eq!(run(Orientation::Vertical { width: 60 }, 96, &[2]), None);
        assert_eq!(run(Orientation::Vertical { width: 160 }, 96, &[]), None);
        assert_eq!(run(Orientation::Horizontal { height: 20 }, 96, &[2]), None);
    }

    #[test]
    fn horizontal_tiles_fit_in_height() {
        for dpi in [96, 120, 144, 192] {
            let height = scale(48, dpi);
            let layout = run(Orientation::Horizontal { height }, dpi, &[2, 1, 2]).unwrap();
            assert_eq!(layout.height, height);
            for row in &layout.rows {
                assert!(inside(&row.label, &layout) && inside(&row.number, &layout));
                assert!(row.label.right() <= row.number.x);
                for bar in &row.bars {
                    assert!(inside(bar, &layout) && bar.y >= row.label.bottom());
                }
            }
            assert!(layout.rows[0].bars[0].right() < layout.rows[1].bars[0].x);
            assert_eq!(layout.rows[2].label.right(), layout.rows[2].label.x + layout.rows[0].label.w);
        }
    }

    #[test]
    fn label_width_follows_the_orientation() {
        let widest = |style: LabelStyle| style.all().iter().map(|label| label.chars().count()).max().unwrap() as i32;
        let label_w = |style| widest(style) * font_spec(FontRole::Label, 96).px * 6 / 10;
        let vertical = run(Orientation::Vertical { width: 160 }, 96, &[2]).unwrap();
        assert_eq!(vertical.label_style, LabelStyle::Short);
        assert_eq!(vertical.rows[0].label.w, label_w(LabelStyle::Short));
        let horizontal = run(Orientation::Horizontal { height: 48 }, 96, &[2]).unwrap();
        assert_eq!(horizontal.label_style, LabelStyle::Long);
        assert_eq!(horizontal.rows[0].label.w, label_w(LabelStyle::Long));
    }
}
