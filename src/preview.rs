//! 見た目を確かめるための画像（PNG）の書き出し。`#[ignore]` のテストで、手で実行する:
//! `$env:NORN_PREVIEW_DIR = "<出力先>"; cargo test write_preview_images -- --ignored`

use std::path::{Path, PathBuf};

use crate::canvas::{Pixmap, Rgba};
use crate::gui_lock::lock_gui_resource_tests;
use crate::layout::{FontRole, FontSpec, Layout, Orientation, Rect, font_spec, layout};
use crate::poller::ServiceId;
use crate::render::{Theme, render};
use crate::state::{Failure, FailureKind, Outcome, ServiceState};
use crate::text::{GdiText, Smoothing, TextRaster};
use crate::usage::{Usage, Window};
use crate::view::{NumberStyle, RowView, Toggles, row_view};

const NOW: i64 = 1_800_000_000;
/// 暗いタスクバー（透明効果なし）の空き部分を画面で読んだ色。
const DARK_TASKBAR: Rgba = Rgba::rgb(0x07, 0x0B, 0x12);
/// 明るいタスクバーの色（仮の値）。
const LIGHT_TASKBAR: Rgba = Rgba::rgb(0xF3, 0xF3, 0xF3);
const SHEET: Rgba = Rgba::rgb(0xD8, 0xD8, 0xD8);
const CAPTION: Rgba = Rgba::rgb(0x10, 0x10, 0x10);
const MARGIN: i32 = 12;

/// PNG（RGBA・8 ビット、圧縮しない deflate）のバイト列。`pixmap` は不透明である前提。
fn png(pixmap: &Pixmap) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    let (width, height) = (pixmap.width() as usize, pixmap.height() as usize);
    let mut raw = Vec::with_capacity(height * (width * 4 + 1));
    for row in pixmap.bgra().chunks(width * 4) {
        raw.push(0);
        for p in row.chunks(4) {
            raw.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, block) in blocks.iter().enumerate() {
        zlib.push(u8::from(i + 1 == blocks.len()));
        let length = block.len() as u16;
        zlib.extend_from_slice(&length.to_le_bytes());
        zlib.extend_from_slice(&(!length).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut header = Vec::new();
    header.extend_from_slice(&(width as u32).to_be_bytes());
    header.extend_from_slice(&(height as u32).to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn usage(five_hour: f64, weekly: f64) -> Usage {
    Usage {
        five_hour: Some(Window { percent: five_hour, resets_at: Some(NOW + 3 * 3600) }),
        weekly: Some(Window { percent: weekly, resets_at: Some(NOW + 3 * 86_400) }),
        models: Vec::new(),
    }
}

fn fetched(five_hour: f64, weekly: f64) -> ServiceState {
    ServiceState::default().apply(NOW - 60, Outcome::Fetched(usage(five_hour, weekly)))
}

/// 3つのサービスのふだんの例（Muse Code は要ログイン）。
fn typical() -> Vec<(ServiceId, ServiceState)> {
    vec![
        (ServiceId::Claude, fetched(17.0, 59.0)),
        (ServiceId::Codex, fetched(85.0, 2.0)),
        (ServiceId::Muse, ServiceState::default().apply(NOW, Outcome::NeedsLogin)),
    ]
}

/// 画像を組み立てる台紙。
struct Sheet {
    pixmap: Pixmap,
    text: GdiText,
}

impl Sheet {
    fn new(width: i32, height: i32, smoothing: Smoothing) -> Sheet {
        let mut pixmap = Pixmap::new(width, height);
        pixmap.fill_rect(Rect { x: 0, y: 0, w: width, h: height }, SHEET);
        Sheet { pixmap, text: GdiText::new(smoothing).unwrap() }
    }

    fn caption(&mut self, x: i32, y: i32, text: &str) {
        let mask = self.text.render(text, FontSpec { px: 12, weight: 400 });
        self.pixmap.draw_mask(x, y, &mask, CAPTION);
    }

    /// 行を描いて、左上 `(x, y)` にタスクバーの色の台を敷いて置く。描いた行と置き場所を返す。
    #[allow(clippy::too_many_arguments)]
    fn panel(
        &mut self,
        x: i32,
        y: i32,
        rows: &[RowView],
        orientation: Orientation,
        dpi: u32,
        style: NumberStyle,
        dark: bool,
    ) -> Layout {
        let text = &mut self.text;
        let mut measure = |s: &str, role: FontRole| text.measure(s, font_spec(role, dpi));
        let placed = layout(orientation, dpi, rows, style, &mut measure).expect("rows must fit");
        let drawn = render(rows, &placed, &Theme::for_taskbar(dark), dpi, &mut self.text);
        let background = if dark { DARK_TASKBAR } else { LIGHT_TASKBAR };
        self.pixmap.fill_rect(Rect { x, y, w: drawn.width(), h: drawn.height() }, background);
        self.pixmap.draw_pixmap(x, y, &drawn);
        placed
    }

    fn save(&self, dir: &Path, name: &str, factor: i32) {
        let image = if factor == 1 { self.pixmap.clone() } else { self.pixmap.enlarged(factor) };
        std::fs::write(dir.join(name), png(&image)).unwrap();
    }
}

fn rows(states: &[(ServiceId, ServiceState)], style: NumberStyle) -> Vec<RowView> {
    states.iter().filter_map(|(id, state)| row_view(*id, state, Toggles::ALL, style, NOW)).collect()
}

fn output_dir() -> PathBuf {
    let dir = std::env::var_os("NORN_PREVIEW_DIR").expect("set NORN_PREVIEW_DIR to the output folder");
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const VERTICAL: Orientation = Orientation::Vertical { width: 160 };

/// 数字の出し方と、Muse Code の行（灰色で `--`・出さない）の比べ。
fn compare(dir: &Path) {
    let mut sheet = Sheet::new(4 * (160 + MARGIN) + MARGIN, 150, Smoothing::ClearTypeAveraged);
    let without_muse: Vec<_> = typical().into_iter().filter(|(id, _)| *id != ServiceId::Muse).collect();
    let cases = [
        ("A: 5h only", typical(), NumberStyle::First),
        ("B: 5h/week", typical(), NumberStyle::Both),
        ("C: A, no MUS", without_muse.clone(), NumberStyle::First),
        ("D: B, no MUS", without_muse, NumberStyle::Both),
    ];
    for (i, (name, states, style)) in cases.into_iter().enumerate() {
        let x = MARGIN + i as i32 * (160 + MARGIN);
        sheet.caption(x, 8, name);
        sheet.panel(x, 30, &rows(&states, style), VERTICAL, 96, style, true);
    }
    sheet.save(dir, "1-compare.png", 2);
}

/// 0〜130% の色の見本（暗い・明るいタスクバー）。
fn colors(dir: &Path) {
    let states: Vec<_> = (0..=13).map(|i| (ServiceId::Claude, fetched(f64::from(i * 10), 59.0))).collect();
    let mut sheet = Sheet::new(2 * (160 + MARGIN) + MARGIN, 340, Smoothing::ClearTypeAveraged);
    for (i, dark) in [true, false].into_iter().enumerate() {
        let x = MARGIN + i as i32 * (160 + MARGIN);
        sheet.caption(x, 8, if dark { "dark" } else { "light (bg assumed)" });
        sheet.panel(x, 30, &rows(&states, NumberStyle::First), VERTICAL, 96, NumberStyle::First, dark);
    }
    sheet.save(dir, "2-colors.png", 2);
}

/// 状態ごとの見せ方。行の右に状態の名前を書く。
fn states(dir: &Path) {
    let failure = || Outcome::Failed(Failure::new(FailureKind::Network, "timeout"));
    let mut reset_passed = usage(80.0, 50.0);
    reset_passed.five_hour.as_mut().unwrap().resets_at = Some(NOW - 1);
    let with_last = |outcome| fetched(42.0, 71.0).apply(NOW, outcome);
    let cases: Vec<(&str, ServiceState)> = vec![
        ("not fetched yet", ServiceState::default()),
        ("ok", fetched(42.0, 71.0)),
        ("rate limited, last value", with_last(Outcome::RateLimited { retry_after: Some(600) })),
        ("token expired, last value", with_last(Outcome::Expired)),
        ("error, last value", with_last(failure())),
        ("error, no value", ServiceState::default().apply(NOW, failure())),
        ("needs login, no value", ServiceState::default().apply(NOW, Outcome::NeedsLogin)),
        ("needs login, last value", with_last(Outcome::NeedsLogin)),
        ("no plan", ServiceState::default().apply(NOW, Outcome::NoPlan)),
        (
            "5h reset passed (rate limited)",
            ServiceState::default()
                .apply(NOW - 600, Outcome::Fetched(reset_passed))
                .apply(NOW, Outcome::RateLimited { retry_after: None }),
        ),
    ];
    let mut sheet = Sheet::new(160 + 2 * MARGIN + 200, 270, Smoothing::ClearTypeAveraged);
    let style = NumberStyle::Both;
    let row_views: Vec<RowView> =
        cases.iter().map(|(_, state)| row_view(ServiceId::Claude, state, Toggles::ALL, style, NOW).unwrap()).collect();
    sheet.caption(MARGIN, 8, "states (5h/week)");
    let placed = sheet.panel(MARGIN, 30, &row_views, VERTICAL, 96, style, true);
    for ((name, _), row) in cases.iter().zip(&placed.rows) {
        sheet.caption(MARGIN + 160 + 8, 30 + row.label.y + 3, name);
    }
    sheet.save(dir, "3-states.png", 2);
}

/// DPI ごとの大きさ（実寸。タスクバーの幅も同じ割合で広がる前提）。
fn dpi(dir: &Path) {
    let dpis = [96, 120, 144, 192];
    let width: i32 = dpis.iter().map(|&d| crate::layout::scale(160, d) + MARGIN).sum::<i32>() + MARGIN;
    let mut sheet = Sheet::new(width, 190, Smoothing::ClearTypeAveraged);
    let mut x = MARGIN;
    for dpi in dpis {
        sheet.caption(x, 8, &format!("{}%", dpi * 100 / 96));
        let w = crate::layout::scale(160, dpi);
        sheet.panel(
            x,
            30,
            &rows(&typical(), NumberStyle::First),
            Orientation::Vertical { width: w },
            dpi,
            NumberStyle::First,
            true,
        );
        x += w + MARGIN;
    }
    sheet.save(dir, "4-dpi.png", 1);
}

/// 横置き（高さ 48 は仮の値）。
fn horizontal(dir: &Path) {
    let mut sheet = Sheet::new(520, 170, Smoothing::ClearTypeAveraged);
    let orientation = Orientation::Horizontal { height: 48 };
    for (i, style) in [NumberStyle::First, NumberStyle::Both].into_iter().enumerate() {
        let y = 8 + i as i32 * 80;
        sheet.caption(
            MARGIN,
            y,
            if i == 0 { "horizontal, height 48 (assumed): 5h only" } else { "horizontal: 5h/week" },
        );
        sheet.panel(MARGIN, y + 22, &rows(&typical(), style), orientation, 96, style, true);
    }
    sheet.save(dir, "5-horizontal.png", 2);
}

/// 文字のなめらかにし方の比べ（4 倍に広げる）。
fn smoothing(dir: &Path) {
    for (smoothing, name) in
        [(Smoothing::ClearTypeAveraged, "6-cleartype-averaged.png"), (Smoothing::Grayscale, "6-grayscale.png")]
    {
        let mut sheet = Sheet::new(160 + 2 * MARGIN, 100, smoothing);
        sheet.caption(MARGIN, 8, &format!("{smoothing:?} ({})", sheet.text.face()));
        sheet.panel(MARGIN, 30, &rows(&typical(), NumberStyle::Both), VERTICAL, 96, NumberStyle::Both, true);
        sheet.save(dir, name, 4);
    }
}

#[test]
#[ignore = "writes preview images to NORN_PREVIEW_DIR"]
fn write_preview_images() {
    let _guard = lock_gui_resource_tests();
    let dir = output_dir();
    compare(&dir);
    colors(&dir);
    states(&dir);
    dpi(&dir);
    horizontal(&dir);
    smoothing(&dir);
}

#[test]
fn png_has_valid_structure() {
    let mut pixmap = Pixmap::new(3, 2);
    pixmap.fill_rect(Rect { x: 0, y: 0, w: 3, h: 2 }, Rgba::rgb(1, 2, 3));
    let bytes = png(&pixmap);
    assert_eq!(&bytes[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    assert_eq!(&bytes[12..16], b"IHDR");
    assert_eq!(&bytes[bytes.len() - 8..bytes.len() - 4], b"IEND");
    // 中身の無い IEND の CRC32 は決まった値。
    assert_eq!(&bytes[bytes.len() - 4..], &[0xAE, 0x42, 0x60, 0x82]);
    // 幅 3・高さ 2。
    assert_eq!(&bytes[16..24], &[0, 0, 0, 3, 0, 0, 0, 2]);
}
