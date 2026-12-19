//! タスクバーの中の置き場所を決める。座標はすべてタスクバーのクライアント座標。
//!
//! 末尾側の基準（通知領域の始まり、無ければタスクバーの末尾）から先頭側へ探し、
//! 避ける矩形と重ならない、基準にいちばん近い位置に置く。ほかのアプリの子ウィンドウは動かさず、NORN が譲る。

use crate::layout::Rect;

/// タスクバーのクライアント領域と、置くときに避けるもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Surroundings {
    /// クライアント領域の幅と高さ。
    pub width: i32,
    pub height: i32,
    /// 末尾側の基準（縦置きなら y、横置きなら x）。`None` ならタスクバーの末尾。
    pub anchor: Option<i32>,
    /// 重ねない矩形（通知領域、ほかのアプリの子ウィンドウ）。幅か高さが 0 以下のものは無視する。
    pub avoid: Vec<Rect>,
}

impl Surroundings {
    /// 縦置き（高さが幅より大きい）か。
    pub fn is_vertical(&self) -> bool {
        self.height > self.width
    }

    /// 通知まわりの要素（時計など。HWND が無く、UI オートメーションで読んだもの）を足す。
    /// 要素は避ける矩形にし、基準は今の基準と要素の始まりのうち、先頭側のものにする。幅か高さが 0 以下の要素は無視する。
    pub fn with_tray_area(mut self, area: &[Rect]) -> Surroundings {
        let vertical = self.is_vertical();
        for rect in area.iter().filter(|r| r.w > 0 && r.h > 0) {
            let start = if vertical { rect.y } else { rect.x };
            self.anchor = Some(self.anchor.map_or(start, |anchor| anchor.min(start)));
            self.avoid.push(*rect);
        }
        self
    }
}

/// 並ぶ向きの長さ `length`（1 以上）の置き場所。並ぶ向きに直交する辺は、タスクバーの太さいっぱいにする。
/// 先頭まで探しても入らないとき、クライアント領域が空のときは `None`。
pub fn place(surroundings: &Surroundings, length: i32) -> Option<Rect> {
    assert!(length > 0, "length must be positive: {length}");
    let Surroundings { width, height, anchor, avoid } = surroundings;
    if *width <= 0 || *height <= 0 {
        return None;
    }
    let vertical = surroundings.is_vertical();
    let (total, thickness) = if vertical { (*height, *width) } else { (*width, *height) };
    // 太さの向きで重なる矩形だけを、並ぶ向きの区間 [始まり, 終わり) にする。
    let blocked: Vec<(i32, i32)> = avoid
        .iter()
        .filter(|r| r.w > 0 && r.h > 0)
        .filter_map(|r| {
            let (start, len, cross_start, cross_len) =
                if vertical { (r.y, r.h, r.x, r.w) } else { (r.x, r.w, r.y, r.h) };
            (cross_start < thickness && cross_start + cross_len > 0).then_some((start, start + len))
        })
        .collect();
    let mut start = anchor.unwrap_or(total).min(total) - length;
    // 重なる区間があれば、そのうち最も先頭側の始まりの手前へずらす。`start` は減り続けるので終わる。
    while start >= 0 {
        let end = start + length;
        match blocked.iter().filter(|(b_start, b_end)| *b_start < end && *b_end > start).map(|(b, _)| *b).min() {
            Some(blocked_start) => start = blocked_start - length,
            None => {
                return Some(if vertical {
                    Rect { x: 0, y: start, w: thickness, h: length }
                } else {
                    Rect { x: start, y: 0, w: length, h: thickness }
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertical(anchor: Option<i32>, avoid: Vec<Rect>) -> Surroundings {
        Surroundings { width: 160, height: 1440, anchor, avoid }
    }

    const NOTIFY: Rect = Rect { x: 0, y: 1137, w: 160, h: 303 };
    const WINSTATS: Rect = Rect { x: 0, y: 1076, w: 160, h: 60 };

    #[test]
    fn main_taskbar_of_this_pc_yields_to_winstats() {
        // 2026-12-19 のこの PC のメインのタスクバー（縦置き、幅 160）。
        let placed = place(&vertical(Some(1137), vec![NOTIFY, WINSTATS]), 66);
        assert_eq!(placed, Some(Rect { x: 0, y: 1010, w: 160, h: 66 }));
        // winstats が無ければ通知領域のすぐ上。
        assert_eq!(place(&vertical(Some(1137), vec![NOTIFY]), 66), Some(Rect { x: 0, y: 1071, w: 160, h: 66 }));
    }

    #[test]
    fn without_anchor_uses_the_end() {
        assert_eq!(place(&vertical(None, vec![]), 66), Some(Rect { x: 0, y: 1374, w: 160, h: 66 }));
        // 基準がタスクバーの外でも末尾で止める。
        assert_eq!(place(&vertical(Some(5000), vec![]), 66), Some(Rect { x: 0, y: 1374, w: 160, h: 66 }));
    }

    #[test]
    fn skips_chained_obstacles_and_gaps_too_small() {
        let avoid = vec![
            Rect { x: 0, y: 900, w: 160, h: 100 },
            Rect { x: 0, y: 1030, w: 160, h: 70 }, // 1000〜1030 の隙間（30）には入らない
        ];
        assert_eq!(place(&vertical(Some(1100), avoid.clone()), 40).map(|r| r.y), Some(860));
        // 隙間にちょうど入る長さなら入る。
        assert_eq!(place(&vertical(Some(1100), avoid), 30).map(|r| r.y), Some(1000));
    }

    #[test]
    fn ignores_empty_rects_and_rects_off_the_cross_axis() {
        // どれも、並ぶ向きでは末尾の候補（1374〜1440）と重なる位置に置く。
        let avoid = vec![
            Rect { x: 0, y: 1400, w: 0, h: 40 },
            Rect { x: 0, y: 1400, w: 160, h: 0 },
            Rect { x: 160, y: 1400, w: 40, h: 40 }, // 右の外
            Rect { x: -40, y: 1400, w: 40, h: 40 }, // 左の外
        ];
        assert_eq!(place(&vertical(None, avoid), 66).map(|r| r.y), Some(1374));
        // 一部でも太さの向きに重なれば避ける。
        let partial = vec![Rect { x: 150, y: 1400, w: 40, h: 40 }];
        assert_eq!(place(&vertical(None, partial), 66).map(|r| r.y), Some(1334));
    }

    #[test]
    fn returns_none_when_nothing_fits() {
        // 先頭にちょうど入る。
        assert_eq!(place(&vertical(Some(66), vec![]), 66).map(|r| r.y), Some(0));
        // 1 ピクセル足りない。
        assert_eq!(place(&vertical(Some(65), vec![]), 66), None);
        assert_eq!(place(&vertical(Some(-10), vec![]), 1), None);
        assert_eq!(place(&vertical(Some(1137), vec![Rect { x: 0, y: 0, w: 160, h: 1137 }]), 1), None);
        assert_eq!(place(&Surroundings { width: 0, height: 1440, anchor: None, avoid: vec![] }, 1), None);
        assert_eq!(place(&Surroundings { width: 160, height: 0, anchor: None, avoid: vec![] }, 1), None);
    }

    #[test]
    fn horizontal_places_along_x() {
        let surroundings = Surroundings {
            width: 1920,
            height: 48,
            anchor: Some(1700),
            avoid: vec![Rect { x: 1700, y: 0, w: 220, h: 48 }, Rect { x: 1600, y: 0, w: 60, h: 48 }],
        };
        assert!(!surroundings.is_vertical());
        assert_eq!(place(&surroundings, 80), Some(Rect { x: 1520, y: 0, w: 80, h: 48 }));
        assert_eq!(place(&surroundings, 40), Some(Rect { x: 1660, y: 0, w: 40, h: 48 }));
    }

    #[test]
    fn tray_area_becomes_the_anchor() {
        // 2026-12-19 のこの PC の下のサブのタスクバー（高さ 1080、時計が y=1036〜1072）。
        let clock = Rect { x: 19, y: 1036, w: 122, h: 36 };
        let secondary = Surroundings { width: 160, height: 1080, anchor: None, avoid: vec![] }.with_tray_area(&[clock]);
        assert_eq!(secondary.anchor, Some(1036));
        assert_eq!(place(&secondary, 66), Some(Rect { x: 0, y: 970, w: 160, h: 66 }));
        // 今の基準より末尾側の要素は、基準を変えない。
        let with_notify = vertical(Some(1137), vec![]).with_tray_area(&[Rect { x: 0, y: 1300, w: 160, h: 40 }]);
        assert_eq!(with_notify.anchor, Some(1137));
        // 先頭側にある要素が基準になる。
        let bell = vertical(None, vec![]).with_tray_area(&[clock, Rect { x: 0, y: 990, w: 160, h: 40 }]);
        assert_eq!(bell.anchor, Some(990));
        // 空の要素は無視する。
        let empty = vertical(None, vec![]).with_tray_area(&[Rect { x: 0, y: 900, w: 0, h: 40 }]);
        assert_eq!((empty.anchor, empty.avoid.len()), (None, 0));
        // 横置きは x。
        let horizontal = Surroundings { width: 1920, height: 48, anchor: None, avoid: vec![] }
            .with_tray_area(&[Rect { x: 1800, y: 6, w: 100, h: 36 }]);
        assert_eq!(horizontal.anchor, Some(1800));
    }

    #[test]
    #[should_panic]
    fn rejects_zero_length() {
        place(&vertical(None, vec![]), 0);
    }
}
