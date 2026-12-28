//! The settlement's frame: the surface map as text cells with its own six panel rows under it. This
//! is all the settlement shows: it has no 3D scene and no panels in the UI layer.
//!
//! What a cell shows, from the stored settlement and the surface map. The ring is the ground
//! around the furnace that its heat keeps above about -10 degrees C.
//!
//! | glyph | meaning |
//! |---|---|
//! | `O` | the furnace (hot while it burns, ember at zero fuel) |
//! | `W S T N` | a woodcutter, stoker, torchmaker or tender site in the ring, bright when staffed |
//! | `w s t n` | the same site outside the ring: it is dormant and its villager idles |
//! | `>` | the stairs down to the ruin |
//! | `.` | the melted core: the ring cells above 0 degrees C around the furnace |
//! | `:` | the edge of the ring, next to open ground outside it |
//! | `,` | the rest of the ring |
//! | `-` | cold ground outside the ring |
//! | `'` | open sky |
//! | `v` | a cold vent |
//! | `#` | a wall |
//!
//! A site whose job is not open yet is drawn as the ground under it.
//!
//! The panel rows and the summary lines are English written in this file, not text from the UI's
//! string tables. The summary reaches this file as keys and numbers ([`SummaryLine`]); a key
//! [`summary_text`] does not know shows as the key and its numbers, so nothing is lost, and a test
//! checks that it knows every key `rimedelve_game` emits.

use crate::cells::{Cell, CellBuffer, palette};
use rimedelve_game::{Campaign, Job, PartyKind, Pos, Settlement, Summary, SummaryLine};

/// The rows under the map: fuel, days left, workers, the ring, the order and the party.
pub const SETTLEMENT_PANEL_ROWS: u16 = 6;

/// The background of the ring's cells: a little warmer than the usual one, so the ring stands out.
const RING_BG: [u8; 3] = [0x1c, 0x14, 0x10];

/// The surface map as plain data, handed in by the client (`rimedelve_render` does not depend on
/// `rimedelve_world`): walls, vents, open sky, the stairs and the ring's edge.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceTiles<'a> {
    pub w: u16,
    pub h: u16,
    /// One flag per tile, index `x + w * y`: a wall.
    pub solid: &'a [bool],
    pub vents: &'a [Pos],
    pub sky: &'a [Pos],
    pub stairs: Pos,
    /// `Settlement::edge_cells`: ring cells with an open four-neighbour outside the ring.
    pub edge: &'a [Pos],
}

/// What the frame is drawn from.
#[derive(Debug, Clone, Copy)]
pub struct SettlementView<'a> {
    pub campaign: &'a Campaign,
    pub tiles: SurfaceTiles<'a>,
    /// Whole days the fuel lasts at the burn of the stokers now working.
    pub days_left: u32,
    pub ticks_per_hour: u16,
    /// The most fuel the furnace holds, in thousandths of a unit.
    pub cap_milli: u32,
    /// The last return's summary, drawn over the map's top-left corner while it is `Some`.
    pub summary: Option<&'a Summary>,
}

/// Thousandths of a unit as units with one decimal, rounded down: `200000` is `200.0`.
pub fn units(milli: i64) -> String {
    let sign = if milli < 0 { "-" } else { "" };
    let m = milli.unsigned_abs();
    format!("{sign}{}.{}", m / 1000, (m % 1000) / 100)
}

/// The letter of a site's job, upper case.
fn job_letter(job: Job) -> u8 {
    match job {
        Job::Woodcutter => b'W',
        Job::Stoker => b'S',
        Job::Torchmaker => b'T',
        Job::Tender => b'N',
    }
}

/// Per-tile facts, looked up while the map is drawn.
struct Flags {
    edge: Vec<bool>,
    melted: Vec<bool>,
    vent: Vec<bool>,
    sky: Vec<bool>,
}

fn flags(tiles: &SurfaceTiles, s: &Settlement) -> Flags {
    let n = usize::from(tiles.w) * usize::from(tiles.h);
    let mark = |list: &[Pos]| {
        let mut v = vec![false; n];
        for p in list {
            if p.z == 0
                && p.x < tiles.w
                && p.y < tiles.h
                && let Some(slot) =
                    v.get_mut(usize::from(p.x) + usize::from(tiles.w) * usize::from(p.y))
            {
                *slot = true;
            }
        }
        v
    };
    Flags {
        edge: mark(tiles.edge),
        melted: mark(&s.melted_cells()),
        vent: mark(tiles.vents),
        sky: mark(tiles.sky),
    }
}

/// The cell of tile `(x, y)`.
fn tile(view: &SettlementView, s: &Settlement, f: &Flags, x: u16, y: u16) -> Cell {
    let t = &view.tiles;
    let i = usize::from(x) + usize::from(t.w) * usize::from(y);
    let at = |p: Pos| p.x == x && p.y == y && p.z == 0;
    let ring = s.ring.get(i).copied().unwrap_or(false);
    let bg = if ring { RING_BG } else { palette::BACKGROUND };
    let put = |ch: u8, fg: [u8; 3]| Cell::ascii(ch, fg, bg);
    if at(s.furnace) {
        return put(
            b'O',
            if s.fuel_milli > 0 {
                palette::HOT
            } else {
                palette::EMBER
            },
        );
    }
    if let Some(site) = s
        .sites
        .iter()
        .find(|site| site.x == x && site.y == y && s.job_open(site.job))
    {
        let letter = job_letter(site.job);
        return if !site.warm {
            put(letter.to_ascii_lowercase(), palette::DIM)
        } else if site.staffed {
            put(letter, palette::HOT)
        } else {
            put(letter, palette::INK)
        };
    }
    if at(t.stairs) {
        return put(b'>', palette::INK);
    }
    if t.solid.get(i).copied().unwrap_or(false) {
        return put(b'#', palette::DIM);
    }
    if f.vent.get(i).copied().unwrap_or(false) {
        return put(b'v', palette::DIM);
    }
    if f.melted.get(i).copied().unwrap_or(false) {
        return put(b'.', palette::EMBER);
    }
    if f.edge.get(i).copied().unwrap_or(false) {
        return put(b':', palette::INK);
    }
    if ring {
        return put(b',', palette::INK);
    }
    if f.sky.get(i).copied().unwrap_or(false) {
        return put(b'\'', palette::ICE);
    }
    put(b'-', palette::DIM)
}

/// The six panel rows as text, nothing cut: fuel, days left, workers, the ring, the order in which
/// jobs are staffed, and the party (with how many workers lie frozen and for how many descents,
/// while any do).
pub fn settlement_rows(view: &SettlementView) -> [String; 6] {
    let Some(s) = view.campaign.settlement.as_ref() else {
        return [
            "no settlement".to_string(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ];
    };
    let hour = s.tick / u64::from(view.ticks_per_hour.max(1));
    let working = s
        .staffed_count()
        .saturating_sub(usize::from(s.idle_workers()));
    let pool = view.campaign.pool;
    let order: Vec<&str> = s.order.iter().map(|j| j.name()).collect();
    let party = match view.campaign.descending {
        None => "no party below".to_string(),
        Some(down) => match down.kind {
            PartyKind::Villagers => "party below: villagers".to_string(),
            PartyKind::Volunteers => "party below: volunteers".to_string(),
        },
    };
    let cost = view.campaign.running_cost();
    let party = if cost.workers_frozen > 0 {
        format!(
            "{party}  frozen {} workers for {} descents",
            cost.workers_frozen, cost.descents
        )
    } else {
        party
    };
    [
        format!(
            "fuel {}/{}  furnace {}",
            units(i64::from(s.fuel_milli)),
            units(i64::from(view.cap_milli)),
            if s.fuel_milli > 0 { "lit" } else { "ember" }
        ),
        format!("days left {}  tick {}  hour {hour}", view.days_left, s.tick),
        format!(
            "workers {}/{} home  working {working}  idle {}",
            pool.home,
            pool.start,
            s.idle_workers()
        ),
        format!(
            "ring {}  melted {}  relics {}  lantern {}",
            s.ring_radius(),
            s.melted_cells().len(),
            s.relics,
            if s.lantern { "yes" } else { "no" }
        ),
        format!("order {}", order.join(" ")),
        party,
    ]
}

/// The summary keys `rimedelve_game` emits (`settlement/summary.rs`), each with an English line in
/// [`summary_text`].
pub const SUMMARY_KEYS: [&str; 15] = [
    "summary.away",
    "summary.stock",
    "summary.fuel_burned",
    "summary.fuel_made",
    "summary.fuel_hauled",
    "summary.fuel_credited",
    "summary.fuel_wasted",
    "summary.fuel_now",
    "summary.stopped_at_zero",
    "summary.dormant",
    "summary.workers_away",
    "summary.frozen",
    "summary.relics",
    "summary.upgrade",
    "summary.unlocked",
];

/// The English for one summary line. A key this table does not know, or a line with fewer
/// numbers than its key takes, shows as the key and its numbers.
pub fn summary_text(line: &SummaryLine) -> String {
    let a = |i: usize| line.args.get(i).copied();
    let text = match (line.key, a(0), a(1), a(2)) {
        ("summary.away", Some(away), Some(run), _) => Some(format!("away {away} hours, {run} run")),
        ("summary.stock", Some(start), Some(end), _) => {
            Some(format!("stock {} to {}", units(start), units(end)))
        }
        ("summary.fuel_burned", Some(m), _, _) => Some(format!("burned {}", units(m))),
        ("summary.fuel_made", Some(m), _, _) => Some(format!("woodcutters made {}", units(m))),
        ("summary.fuel_hauled", Some(m), Some(by), _) => Some(format!(
            "hauled {} by {}",
            units(m),
            if by == 0 { "villagers" } else { "volunteers" }
        )),
        ("summary.fuel_credited", Some(m), _, _) => Some(format!("credited {}", units(m))),
        ("summary.fuel_wasted", Some(m), _, _) => Some(format!("wasted over the cap {}", units(m))),
        ("summary.fuel_now", Some(m), Some(days), _) => {
            Some(format!("fuel now {}, {days} days left", units(m)))
        }
        ("summary.stopped_at_zero", Some(hours), Some(revived), _) => Some(format!(
            "the fuel ran out after {hours} hours{}",
            if revived == 0 {
                ""
            } else {
                ", the haul relit it"
            }
        )),
        ("summary.dormant", _, _, _) if !line.args.is_empty() => {
            let ids: Vec<String> = line.args.iter().map(i64::to_string).collect();
            Some(format!("dormant sites {}", ids.join(" ")))
        }
        ("summary.workers_away", Some(n), _, _) => Some(format!("{n} workers away")),
        ("summary.frozen", Some(w), Some(d), _) => {
            Some(format!("{w} workers frozen for {d} descents"))
        }
        ("summary.relics", Some(found), Some(stock), _) => {
            Some(format!("relics found {found}, in stock {stock}"))
        }
        ("summary.upgrade", Some(owned), Some(stock), Some(price)) => Some(if owned == 0 {
            format!("lantern costs {price} relics, in stock {stock}")
        } else {
            "lantern bought".to_string()
        }),
        ("summary.unlocked", Some(bit), _, _) => Some(format!(
            "opened: {}",
            match bit {
                1 => "stoker sites",
                2 => "torchmaker site",
                4 => "party panel",
                8 => "tender site",
                16 => "first descent",
                _ => "something new",
            }
        )),
        _ => None,
    };
    text.unwrap_or_else(|| {
        let args: Vec<String> = line.args.iter().map(i64::to_string).collect();
        format!("{} {}", line.key, args.join(" "))
            .trim_end()
            .to_string()
    })
}

/// The top-left tile of the window onto the map: the furnace in the middle where the map is
/// larger than the window, the map's own corner where it is not.
fn window_origin(view: &SettlementView, cols: u16, rows: u16, furnace: Pos) -> (u16, u16) {
    let pick = |size: u16, room: u16, at: u16| {
        let max = size.saturating_sub(room);
        at.saturating_sub(room / 2).min(max)
    };
    (
        pick(view.tiles.w, cols, furnace.x),
        pick(view.tiles.h, rows, furnace.y),
    )
}

/// The frame: the map above, the six panel rows at the bottom, the summary over the map's
/// top-left corner while the view has one. On a grid with fewer than seven rows the panel keeps
/// its first rows and the map has none.
pub fn settlement_frame(view: &SettlementView, cols: u16, rows: u16) -> CellBuffer {
    let mut out = CellBuffer::new(cols, rows);
    let panel = SETTLEMENT_PANEL_ROWS.min(rows);
    let world_rows = rows - panel;
    if let Some(s) = view.campaign.settlement.as_ref() {
        let f = flags(&view.tiles, s);
        let (ox, oy) = window_origin(view, cols, world_rows, s.furnace);
        for row in 0..world_rows {
            for col in 0..cols {
                let (x, y) = (ox.saturating_add(col), oy.saturating_add(row));
                if x < view.tiles.w && y < view.tiles.h {
                    out.put(col, row, tile(view, s, &f, x, y));
                }
            }
        }
    }
    if let Some(summary) = view.summary {
        draw_summary(&mut out, summary, world_rows);
    }
    for (i, text) in settlement_rows(view).iter().enumerate() {
        let row = world_rows + u16::try_from(i).unwrap_or(u16::MAX);
        if row < rows {
            out.put_str(0, row, text, palette::INK);
        }
    }
    out
}

/// The summary as a box over the map's top-left corner: a title, one English line for each
/// summary line and a border, cut to the room the map has.
fn draw_summary(out: &mut CellBuffer, summary: &Summary, world_rows: u16) {
    let mut lines = vec!["return summary".to_string()];
    lines.extend(summary.lines.iter().map(summary_text));
    let width = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) + 4;
    let width = u16::try_from(width).unwrap_or(u16::MAX).min(out.cols);
    let height = u16::try_from(lines.len() + 2)
        .unwrap_or(u16::MAX)
        .min(world_rows);
    for row in 0..height {
        for col in 0..width {
            let edge_row = row == 0 || row + 1 == height;
            let edge_col = col == 0 || col + 1 == width;
            let ch = match (edge_row, edge_col) {
                (true, true) => b'+',
                (true, false) => b'-',
                (false, true) => b'|',
                (false, false) => b' ',
            };
            out.put(col, row, Cell::ascii(ch, palette::INK, palette::BACKGROUND));
        }
    }
    for (i, text) in lines.iter().enumerate() {
        let row = u16::try_from(i + 1).unwrap_or(u16::MAX);
        if row + 1 < height {
            out.put_str(2, row, text, palette::INK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(key: &'static str, args: &[i64]) -> SummaryLine {
        SummaryLine {
            key,
            args: args.to_vec(),
        }
    }

    #[test]
    fn units_are_thousandths_with_one_decimal() {
        assert_eq!(units(0), "0.0");
        assert_eq!(units(200_000), "200.0");
        assert_eq!(units(2_550), "2.5");
        assert_eq!(units(999), "0.9");
        assert_eq!(units(-1_500), "-1.5");
        assert!(
            !units(i64::MIN).is_empty(),
            "the smallest number is not a panic"
        );
    }

    /// The numbers each key takes, as `rimedelve_game` gives them.
    fn sample(key: &'static str) -> SummaryLine {
        match key {
            "summary.away" => line(key, &[27, 27]),
            "summary.stock" => line(key, &[200_000, 190_000]),
            "summary.fuel_hauled" => line(key, &[10_000, 1]),
            "summary.fuel_now" => line(key, &[190_000, 3]),
            "summary.stopped_at_zero" => line(key, &[12, 1]),
            "summary.dormant" => line(key, &[3, 4]),
            "summary.frozen" => line(key, &[3, 2]),
            "summary.relics" => line(key, &[1, 2]),
            "summary.upgrade" => line(key, &[0, 2, 5]),
            "summary.unlocked" => line(key, &[8]),
            _ => line(key, &[5_000]),
        }
    }

    #[test]
    fn every_summary_key_has_an_english_line() {
        for key in SUMMARY_KEYS {
            let text = summary_text(&sample(key));
            assert!(!text.starts_with("summary."), "{key} shows raw: {text}");
            assert!(!text.is_empty(), "{key}");
        }
    }

    #[test]
    fn the_table_holds_exactly_the_keys_rimedelve_game_emits() {
        // Read the emitting source, so a key added there without a line here fails this test.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../rimedelve_game/src/settlement/summary.rs");
        let source = std::fs::read_to_string(path).expect("summary.rs is readable");
        let mut emitted: Vec<&str> = source
            .lines()
            .filter_map(|l| l.split("\"summary.").nth(1))
            .filter_map(|rest| rest.split('"').next())
            .collect();
        emitted.sort_unstable();
        emitted.dedup();
        let mut known: Vec<&str> = SUMMARY_KEYS
            .iter()
            .filter_map(|k| k.strip_prefix("summary."))
            .collect();
        known.sort_unstable();
        assert_eq!(emitted, known);
    }

    #[test]
    fn an_unknown_key_or_a_short_line_shows_the_key_and_its_numbers() {
        assert_eq!(
            summary_text(&line("summary.new_thing", &[1, 2])),
            "summary.new_thing 1 2"
        );
        assert_eq!(
            summary_text(&line("summary.stock", &[1])),
            "summary.stock 1"
        );
        assert_eq!(
            summary_text(&line("summary.dormant", &[])),
            "summary.dormant"
        );
    }

    #[test]
    fn a_frame_with_no_settlement_says_so_and_never_panics() {
        // Nothing is drawn for the map; the first panel row is the message.
        let tiles = SurfaceTiles {
            w: 3,
            h: 3,
            solid: &[],
            vents: &[],
            sky: &[],
            stairs: Pos { x: 0, y: 0, z: 0 },
            edge: &[],
        };
        let level = rimedelve_game::parse_level(rimedelve_game::SCAFFOLD_LEVEL).expect("parses");
        let rules = rimedelve_game::Rules::standard().expect("rules");
        let campaign = Campaign::new(&rimedelve_game::Content {
            rules: &rules,
            ruin: &level,
        });
        let view = SettlementView {
            campaign: &campaign,
            tiles,
            days_left: 0,
            ticks_per_hour: 10,
            cap_milli: 600_000,
            summary: None,
        };
        for (cols, rows) in [(0, 0), (1, 1), (80, 3), (80, 6), (80, 7), (5, 40)] {
            let frame = settlement_frame(&view, cols, rows);
            assert_eq!((frame.cols, frame.rows), (cols, rows));
        }
        assert!(
            settlement_frame(&view, 80, 6)
                .to_text()
                .starts_with("no settlement")
        );
    }
}
