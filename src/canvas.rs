//! 描画先のピクセル。色はアルファを掛けた値（premultiplied）の BGRA で持つ（`UpdateLayeredWindow` に渡す形）。
//! どのピクセルも、色の各値はアルファ以下に保つ。

use crate::layout::Rect;

/// アルファを掛けていない色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 255 }
    }

    /// アルファを `factor`（0 以上 1 以下に丸める）倍にした色。
    pub fn faded(self, factor: f32) -> Rgba {
        Rgba { a: (f32::from(self.a) * factor.clamp(0.0, 1.0)).round() as u8, ..self }
    }
}

/// 文字の濃さ（0〜255）。`coverage` は `width * height` 個で、上の行から並ぶ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mask {
    pub width: i32,
    pub height: i32,
    pub coverage: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixmap {
    width: i32,
    height: i32,
    /// BGRA、premultiplied。上の行から並ぶ。
    data: Vec<u8>,
}

impl Pixmap {
    /// 透明なピクセルの並び。`width`・`height` は 1 以上。
    pub fn new(width: i32, height: i32) -> Pixmap {
        assert!(width >= 1 && height >= 1, "pixmap size must be positive: {width}x{height}");
        Pixmap { width, height, data: vec![0; width as usize * height as usize * 4] }
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    /// BGRA（premultiplied）のバイト列。
    pub fn bgra(&self) -> &[u8] {
        &self.data
    }

    /// `(x, y)` のピクセル（BGRA、premultiplied）。範囲の外なら `None`。
    #[cfg(test)]
    pub fn pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize * self.width as usize + x as usize) * 4;
        Some([self.data[i], self.data[i + 1], self.data[i + 2], self.data[i + 3]])
    }

    /// `(x, y)` に `color` を `coverage`（0 以上 1 以下に丸める）の濃さで重ねる。範囲の外は何もしない。
    fn blend(&mut self, x: i32, y: i32, color: Rgba, coverage: f32) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        let alpha = f32::from(color.a) / 255.0 * coverage.clamp(0.0, 1.0);
        if alpha <= 0.0 {
            return;
        }
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let keep = 1.0 - alpha;
        let source = [color.b, color.g, color.r];
        for (offset, &value) in source.iter().enumerate() {
            let mixed = f32::from(value) * alpha + f32::from(self.data[i + offset]) * keep;
            self.data[i + offset] = mixed.round() as u8;
        }
        let a = (alpha * 255.0 + f32::from(self.data[i + 3]) * keep).round() as u8;
        self.data[i + 3] = a;
        // 丸めで色がアルファを超えないようにする。
        for offset in 0..3 {
            self.data[i + offset] = self.data[i + offset].min(a);
        }
    }

    /// 矩形を塗る（はみ出した部分は捨てる）。
    #[cfg(test)]
    pub fn fill_rect(&mut self, rect: Rect, color: Rgba) {
        for y in rect.y.max(0)..rect.bottom().min(self.height) {
            for x in rect.x.max(0)..rect.right().min(self.width) {
                self.blend(x, y, color, 1.0);
            }
        }
    }

    /// 角を半径 `radius` で丸めた矩形を、縁をなめらかにして塗る。
    pub fn fill_round_rect(&mut self, rect: Rect, radius: f32, color: Rgba) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let half_w = rect.w as f32 / 2.0;
        let half_h = rect.h as f32 / 2.0;
        let radius = radius.clamp(0.0, half_w.min(half_h));
        let center_x = rect.x as f32 + half_w;
        let center_y = rect.y as f32 + half_h;
        for y in rect.y.max(0)..rect.bottom().min(self.height) {
            for x in rect.x.max(0)..rect.right().min(self.width) {
                // 角の丸みを含めた矩形の縁からの距離（内側が負）。
                let qx = (x as f32 + 0.5 - center_x).abs() - (half_w - radius);
                let qy = (y as f32 + 0.5 - center_y).abs() - (half_h - radius);
                let outside = qx.max(0.0).hypot(qy.max(0.0));
                let distance = outside + qx.max(qy).min(0.0) - radius;
                self.blend(x, y, color, 0.5 - distance);
            }
        }
    }

    /// 文字の濃さ `mask` を、左上を `(x, y)` にして `color` で重ねる。
    pub fn draw_mask(&mut self, x: i32, y: i32, mask: &Mask, color: Rgba) {
        for my in 0..mask.height {
            for mx in 0..mask.width {
                let value = mask.coverage[(my * mask.width + mx) as usize];
                if value > 0 {
                    self.blend(x + mx, y + my, color, f32::from(value) / 255.0);
                }
            }
        }
    }

    /// `other` を、左上を `(x, y)` にして重ねる（はみ出した部分は捨てる）。
    #[cfg(test)]
    pub fn draw_pixmap(&mut self, x: i32, y: i32, other: &Pixmap) {
        for oy in 0..other.height {
            for ox in 0..other.width {
                let (tx, ty) = (x + ox, y + oy);
                if tx < 0 || ty < 0 || tx >= self.width || ty >= self.height {
                    continue;
                }
                let [b, g, r, a] = other.pixel(ox, oy).unwrap();
                let i = (ty as usize * self.width as usize + tx as usize) * 4;
                let keep = 1.0 - f32::from(a) / 255.0;
                for (offset, value) in [b, g, r, a].into_iter().enumerate() {
                    let mixed = f32::from(value) + f32::from(self.data[i + offset]) * keep;
                    self.data[i + offset] = mixed.round().min(255.0) as u8;
                }
            }
        }
    }

    /// 完全に透明なピクセルを、アルファ 1 の黒にした並び（ほかのピクセルはそのまま）。
    /// レイヤードウィンドウはアルファ 0 のピクセルでマウスを下へ通すので、範囲の全体でクリックを受けるために使う。
    /// アルファ 1 の黒は、下の色を 1/255 だけ暗くする。
    pub fn hit_testable(&self) -> Pixmap {
        let mut data = self.data.clone();
        for pixel in data.as_chunks_mut::<4>().0 {
            if pixel[3] == 0 {
                *pixel = [0, 0, 0, 1];
            }
        }
        Pixmap { width: self.width, height: self.height, data }
    }

    /// 縦横を `factor` 倍に広げた並び（隣のピクセルの値をそのまま使う）。
    #[cfg(test)]
    pub fn enlarged(&self, factor: i32) -> Pixmap {
        assert!(factor >= 1);
        let mut out = Pixmap::new(self.width * factor, self.height * factor);
        for y in 0..out.height {
            for x in 0..out.width {
                let source = ((y / factor) * self.width + x / factor) as usize * 4;
                let target = (y * out.width + x) as usize * 4;
                out.data[target..target + 4].copy_from_slice(&self.data[source..source + 4]);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn premultiplied(pixmap: &Pixmap) -> bool {
        pixmap.bgra().chunks(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3])
    }

    #[test]
    #[should_panic]
    fn empty_size_is_rejected() {
        Pixmap::new(0, 1);
    }

    #[test]
    fn opaque_fill_and_clipping() {
        let mut pixmap = Pixmap::new(4, 3);
        pixmap.fill_rect(Rect { x: -2, y: 1, w: 4, h: 10 }, Rgba::rgb(10, 20, 30));
        assert_eq!(pixmap.pixel(0, 1), Some([30, 20, 10, 255]));
        assert_eq!(pixmap.pixel(1, 2), Some([30, 20, 10, 255]));
        assert_eq!(pixmap.pixel(2, 1), Some([0, 0, 0, 0]));
        assert_eq!(pixmap.pixel(0, 0), Some([0, 0, 0, 0]));
        assert_eq!(pixmap.pixel(4, 0), None);
    }

    #[test]
    fn translucent_layers_stay_premultiplied() {
        let mut pixmap = Pixmap::new(8, 8);
        let colors = [Rgba { r: 255, g: 128, b: 3, a: 77 }, Rgba { r: 1, g: 255, b: 254, a: 200 }, Rgba::rgb(9, 9, 9)];
        for (i, color) in colors.iter().enumerate() {
            pixmap.fill_round_rect(Rect { x: i as i32, y: 0, w: 7, h: 5 }, 2.5, *color);
            pixmap.fill_rect(Rect { x: 0, y: i as i32 * 2, w: 3, h: 2 }, color.faded(0.33));
        }
        let mask = Mask { width: 3, height: 2, coverage: vec![0, 1, 127, 128, 254, 255] };
        pixmap.draw_mask(4, 5, &mask, Rgba { r: 250, g: 5, b: 99, a: 151 });
        assert!(premultiplied(&pixmap));
        let mut sheet = Pixmap::new(10, 10);
        sheet.fill_rect(Rect { x: 0, y: 0, w: 10, h: 10 }, Rgba { r: 30, g: 40, b: 50, a: 100 });
        sheet.draw_pixmap(1, 1, &pixmap);
        assert!(premultiplied(&sheet));
    }

    #[test]
    fn half_coverage_blends_half() {
        let mut pixmap = Pixmap::new(1, 1);
        let mask = Mask { width: 1, height: 1, coverage: vec![128] };
        pixmap.draw_mask(0, 0, &mask, Rgba::rgb(200, 100, 0));
        assert_eq!(pixmap.pixel(0, 0), Some([0, 50, 100, 128]));
    }

    #[test]
    fn round_rect_edges_are_partial() {
        let mut pixmap = Pixmap::new(20, 4);
        pixmap.fill_round_rect(Rect { x: 0, y: 0, w: 20, h: 4 }, 2.0, Rgba::rgb(255, 255, 255));
        // 中央は塗りつぶし、角は一部だけ。
        assert_eq!(pixmap.pixel(10, 2).unwrap()[3], 255);
        let corner = pixmap.pixel(0, 0).unwrap()[3];
        assert!(corner > 0 && corner < 255, "{corner}");
        // 幅 0 の矩形は何もしない。
        let before = pixmap.clone();
        pixmap.fill_round_rect(Rect { x: 0, y: 0, w: 0, h: 4 }, 2.0, Rgba::rgb(0, 0, 0));
        assert_eq!(pixmap, before);
    }

    #[test]
    fn hit_testable_fills_only_transparent_pixels() {
        let mut pixmap = Pixmap::new(3, 1);
        pixmap.fill_rect(Rect { x: 1, y: 0, w: 1, h: 1 }, Rgba::rgb(1, 2, 3));
        pixmap.fill_rect(Rect { x: 2, y: 0, w: 1, h: 1 }, Rgba { r: 255, g: 255, b: 255, a: 1 });
        let hit = pixmap.hit_testable();
        assert_eq!(hit.pixel(0, 0), Some([0, 0, 0, 1]));
        assert_eq!(hit.pixel(1, 0), Some([3, 2, 1, 255]));
        assert_eq!(hit.pixel(2, 0), pixmap.pixel(2, 0));
        assert!(premultiplied(&hit));
    }

    #[test]
    fn enlarged_repeats_pixels() {
        let mut pixmap = Pixmap::new(2, 1);
        pixmap.fill_rect(Rect { x: 1, y: 0, w: 1, h: 1 }, Rgba::rgb(1, 2, 3));
        let big = pixmap.enlarged(3);
        assert_eq!((big.width(), big.height()), (6, 3));
        assert_eq!(big.pixel(2, 2), Some([0, 0, 0, 0]));
        assert_eq!(big.pixel(3, 0), Some([3, 2, 1, 255]));
    }
}
