//! Rectangles and the layout helpers that cut them: rows, columns, anchors,
//! panel frames, the meter and the fit rule. All integer, all in cells, and
//! none of it panics at the edges of `u16`.

use crate::atlas::UiAtlas;
use crate::cell::{UiBuffer, UiCell, ink};
use crate::text::{Args, Strings, display_cells};

/// A rectangle of UI cells. `x + w` and `y + h` are computed in `u32`, so a
/// rectangle at the end of the `u16` range is safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Rect {
    pub const fn new(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { x, y, w, h }
    }

    /// The first column past the rectangle.
    pub fn right(self) -> u32 {
        u32::from(self.x) + u32::from(self.w)
    }

    /// The first row past the rectangle.
    pub fn bottom(self) -> u32 {
        u32::from(self.y) + u32::from(self.h)
    }

    pub fn is_empty(self) -> bool {
        self.w == 0 || self.h == 0
    }

    /// Whether the cell (`col`, `row`) is inside.
    pub fn contains(self, col: u16, row: u16) -> bool {
        (u32::from(self.x)..self.right()).contains(&u32::from(col))
            && (u32::from(self.y)..self.bottom()).contains(&u32::from(row))
    }

    /// The part both rectangles cover (empty when they do not meet).
    pub fn intersect(self, other: Rect) -> Rect {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= u32::from(x) || bottom <= u32::from(y) {
            return Rect::default();
        }
        Rect {
            x,
            y,
            w: u16::try_from(right - u32::from(x)).unwrap_or(u16::MAX),
            h: u16::try_from(bottom - u32::from(y)).unwrap_or(u16::MAX),
        }
    }

    /// The rectangle shrunk by `n` cells on every side (empty if it vanishes).
    pub fn inset(self, n: u16) -> Rect {
        let twice = n.saturating_mul(2);
        let (x, y) = (
            u32::from(self.x) + u32::from(n),
            u32::from(self.y) + u32::from(n),
        );
        // An inset whose corner is past the last coordinate has no representable place: empty.
        let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
            return Rect::new(u16::MAX, u16::MAX, 0, 0);
        };
        if self.w <= twice || self.h <= twice {
            return Rect::new(x, y, 0, 0);
        }
        Rect {
            x,
            y,
            w: self.w - twice,
            h: self.h - twice,
        }
    }
}

/// Cuts `area` into horizontal bands of the given heights, top to bottom. A
/// height of `None` takes what the fixed bands leave (shared equally when
/// several ask, the first ones getting the remainder). Bands past the bottom
/// are empty rectangles.
pub fn rows(area: Rect, heights: &[Option<u16>]) -> Vec<Rect> {
    cut(area, heights, true)
}

/// Cuts `area` into vertical bands of the given widths, left to right. See [`rows`].
pub fn columns(area: Rect, widths: &[Option<u16>]) -> Vec<Rect> {
    cut(area, widths, false)
}

fn cut(area: Rect, sizes: &[Option<u16>], vertical: bool) -> Vec<Rect> {
    let total = u32::from(if vertical { area.h } else { area.w });
    // The fixed sizes are summed wide and capped at the extent there is to give.
    let fixed_wide: u64 = sizes.iter().flatten().map(|&s| u64::from(s)).sum();
    let fixed = u32::try_from(fixed_wide.min(u64::from(total))).unwrap_or(total);
    let flex = u32::try_from(sizes.iter().filter(|s| s.is_none()).count()).unwrap_or(u32::MAX);
    let spare = total.saturating_sub(fixed);
    let share = spare.checked_div(flex).unwrap_or(0);
    let mut extra = spare.checked_rem(flex).unwrap_or(0);
    let mut at: u32 = 0;
    let mut out = Vec::with_capacity(sizes.len());
    for size in sizes {
        let want = match size {
            Some(s) => u32::from(*s),
            None => {
                let mut n = share;
                if extra > 0 {
                    n += 1;
                    extra -= 1;
                }
                n
            }
        };
        let mut len = want.min(total.saturating_sub(at));
        let base = u32::from(if vertical { area.y } else { area.x });
        // A band whose origin is past the last coordinate has no representable place: it is
        // empty, at the last coordinate, so no two non-empty bands ever share an origin.
        let origin = if let Ok(o) = u16::try_from(base + at) {
            o
        } else {
            len = 0;
            u16::MAX
        };
        at += len;
        let len16 = u16::try_from(len).unwrap_or(u16::MAX);
        out.push(if vertical {
            Rect {
                x: area.x,
                y: origin,
                w: area.w,
                h: len16,
            }
        } else {
            Rect {
                x: origin,
                y: area.y,
                w: len16,
                h: area.h,
            }
        });
    }
    out
}

/// Where [`anchor`] puts a rectangle inside another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

/// A rectangle `w` by `h` placed inside `outer` at `at` (shrunk to fit when larger).
/// Centring rounds down, so the result is the same on every target.
pub fn anchor(outer: Rect, w: u16, h: u16, at: Anchor) -> Rect {
    let w = w.min(outer.w);
    let h = h.min(outer.h);
    let free_w = outer.w - w;
    let free_h = outer.h - h;
    let (fx, fy) = match at {
        Anchor::TopLeft => (0, 0),
        Anchor::Top => (free_w / 2, 0),
        Anchor::TopRight => (free_w, 0),
        Anchor::Left => (0, free_h / 2),
        Anchor::Center => (free_w / 2, free_h / 2),
        Anchor::Right => (free_w, free_h / 2),
        Anchor::BottomLeft => (0, free_h),
        Anchor::Bottom => (free_w / 2, free_h),
        Anchor::BottomRight => (free_w, free_h),
    };
    Rect {
        x: outer.x.saturating_add(fx),
        y: outer.y.saturating_add(fy),
        w,
        h,
    }
}

/// The characters a panel frame is drawn with. Fusion Pixel's box-drawing
/// glyphs are two cells wide, so the shipped frame is plain ASCII.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameChars {
    pub corner: char,
    pub horizontal: char,
    pub vertical: char,
}

/// The frame set the game ships: `+`, `-` and `|`.
pub const ASCII_FRAME: FrameChars = FrameChars {
    corner: '+',
    horizontal: '-',
    vertical: '|',
};

/// Draws a solid panel: fills `rect` with the panel background, draws the
/// frame on its border and, when `title_key` is given, the title (looked up in
/// `strings`) on the top border, one blank cell either side, cut to fit. A
/// rectangle under 3 by 3 gets no border, only the fill, so the call is safe at
/// every size. Returns the inside of the frame (the whole rectangle when there
/// is no border).
pub fn frame(
    buf: &mut UiBuffer,
    atlas: &UiAtlas,
    strings: &Strings,
    rect: Rect,
    title_key: Option<&str>,
) -> Rect {
    buf.fill(rect, UiCell::blank(ink::INK, ink::PANEL));
    if rect.w < 3 || rect.h < 3 {
        return rect;
    }
    let FrameChars {
        corner,
        horizontal,
        vertical,
    } = ASCII_FRAME;
    let left = rect.x;
    let top = rect.y;
    let right = rect.x.saturating_add(rect.w - 1);
    let bottom = rect.y.saturating_add(rect.h - 1);
    let mut edge = |col: u16, row: u16, c: char| {
        buf.put_char(atlas, col, row, c, ink::DIM, ink::PANEL);
    };
    for dx in 1..rect.w - 1 {
        edge(left.saturating_add(dx), top, horizontal);
        edge(left.saturating_add(dx), bottom, horizontal);
    }
    for dy in 1..rect.h - 1 {
        edge(left, top.saturating_add(dy), vertical);
        edge(right, top.saturating_add(dy), vertical);
    }
    for (x, y) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
        edge(x, y, corner);
    }
    if let Some(key) = title_key {
        // Column 1 blank, the title from column 2, a blank after it; never on a corner.
        let room = usize::from(rect.w.saturating_sub(4));
        if room > 0 {
            let title = strings.get(key, &Args::new());
            let shown = fit_to_cells(atlas, &title, room);
            buf.put_char(
                atlas,
                left.saturating_add(1),
                top,
                ' ',
                ink::INK,
                ink::PANEL,
            );
            let used = buf.put_text(
                atlas,
                left.saturating_add(2),
                top,
                &shown,
                ink::ICE,
                ink::PANEL,
            );
            buf.put_char(
                atlas,
                left.saturating_add(2).saturating_add(used),
                top,
                ' ',
                ink::INK,
                ink::PANEL,
            );
        }
    }
    rect.inset(1)
}

/// A bar `cells` cells wide showing `value` of `max`, as `#` for full cells
/// and `.` for empty ones: `[###...]` without the brackets. Rounds by integer
/// arithmetic, but a positive value always shows at least one `#`, and a bar of
/// two or more cells is full only when `value` reaches `max`: 1 of 6 never
/// looks like 0 of 6, nor 5 of 6 like 6 of 6. A `max` of 0 gives an empty bar.
pub fn meter(value: u32, max: u32, cells: u16) -> String {
    let cells32 = u32::from(cells);
    if cells == 0 {
        return String::new();
    }
    let filled = if max == 0 || value == 0 {
        0
    } else if value >= max {
        cells32
    } else {
        // Round to nearest, then keep it strictly between empty and full.
        let n = (u64::from(value) * u64::from(cells32) * 2 + u64::from(max)) / (u64::from(max) * 2);
        let n = u32::try_from(n).unwrap_or(cells32);
        n.clamp(1, cells32.saturating_sub(1).max(1))
    };
    let mut out = String::with_capacity(usize::from(cells));
    for i in 0..cells32 {
        out.push(if i < filled { '#' } else { '.' });
    }
    out
}

/// Cuts `text` to at most `cells` cells, ending in `…` when something was
/// cut. A wide glyph is cut whole, never in half. Unknown characters count as
/// one cell (they draw as tofu).
pub fn fit_to_cells(atlas: &UiAtlas, text: &str, cells: usize) -> String {
    if display_cells(atlas, text) <= cells {
        return text.to_string();
    }
    let ellipsis = '…';
    let ell_w = usize::from(atlas.lookup(ellipsis).map_or(1, |g| g.cells));
    if cells < ell_w {
        return String::new();
    }
    let budget = cells - ell_w;
    let mut out = String::new();
    let mut used = 0usize;
    for c in text.chars() {
        let w = usize::from(atlas.lookup(c).map_or(1, |g| g.cells));
        if used + w > budget {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push(ellipsis);
    out
}

/// One way to say something in a panel: a string key and its arguments.
#[derive(Debug, Clone)]
pub struct Candidate<'a> {
    pub key: &'a str,
    pub args: &'a Args,
}

/// The fit rule: the first of the `candidates` whose text fits in `cells`
/// cells, using each candidate's `.short` variant when the long text does not
/// fit; failing all of them, the last candidate's shortest text cut to the
/// width and ended in `…`. Candidates are in the panel's own priority order,
/// most informative first.
pub fn fit(
    strings: &Strings,
    atlas: &UiAtlas,
    candidates: &[Candidate<'_>],
    cells: usize,
) -> String {
    let mut last = String::new();
    for c in candidates {
        let long = strings.get(c.key, c.args);
        if display_cells(atlas, &long) <= cells {
            return long;
        }
        let short_key = format!("{}.short", c.key);
        if strings.has(&short_key) {
            let short = strings.get(&short_key, c.args);
            if display_cells(atlas, &short) <= cells {
                return short;
            }
            last = short;
        } else {
            last = long;
        }
    }
    fit_to_cells(atlas, &last, cells)
}
