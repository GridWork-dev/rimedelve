//! The GPU cell planes of a drawn frame, read back, and the counts that `turns_gpu.rs` makes over
//! two of them.

use rimedelve_game::{Game, PROVING_LEVEL, parse_level, parse_script, replay};
use rimedelve_render::passes::SceneSession;
use rimedelve_render::passes::readback::{floats, read_texture};
use rimedelve_render::passes::resources::Tex;
use rimedelve_render::scene::GridCamera;

/// The proving level after `script`.
pub fn game(script: &str) -> Game {
    let level = parse_level(PROVING_LEVEL).expect("level parses");
    replay(level, &parse_script(script)).expect("replay").0
}

/// Marks every tile as seen, so that whether a cell draws live or remembered depends on the light
/// alone.
pub fn all_seen(snap: &mut rimedelve_render::scene::FrameSnapshot) {
    for t in &mut snap.tiles {
        t[1] = 1;
    }
}

/// One cell of a drawn frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellData {
    pub glyph: u16,
    pub ink: [u8; 3],
    pub bg: [u8; 3],
}

/// The cell planes of one frame, with each cell's reference world position and material.
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub fg: Vec<u8>,
    pub bg: Vec<u8>,
    /// Per cell: the reference sample's world position and whether a surface covers it.
    pub pos: Vec<([f32; 3], bool)>,
    /// Per cell: the reference material (0 when none).
    pub material: Vec<u8>,
    /// The smoothed zone textures as bytes: zones 0 to 3, then zones 4 and 5 with the albedo mean
    /// and a tag (zone kind, live or remembered, material). This is the history the next frame
    /// reads.
    pub zones: Vec<u8>,
    /// The camera that drew it.
    pub camera: GridCamera,
}

impl Frame {
    pub fn cell(&self, c: usize, r: usize) -> CellData {
        let at = (r * self.w + c) * 4;
        CellData {
            glyph: u16::from(self.fg[at]) | (u16::from(self.bg[at + 3]) << 8),
            ink: [self.fg[at + 1], self.fg[at + 2], self.fg[at + 3]],
            bg: [self.bg[at], self.bg[at + 1], self.bg[at + 2]],
        }
    }

    /// The window's cells: the grid less its one-cell margin on every side.
    pub fn window(&self) -> impl Iterator<Item = (usize, usize)> + use<> {
        let (w, h) = (self.w, self.h);
        (1..h.saturating_sub(1)).flat_map(move |r| (1..w.saturating_sub(1)).map(move |c| (c, r)))
    }

    /// How many cells of the window are not blank (a surface covers them).
    pub fn covered(&self) -> usize {
        self.window()
            .filter(|&(c, r)| self.pos[r * self.w + c].1)
            .count()
    }

    /// The cells that differ between two frames of one grid size, as `(glyph, any)`: glyph
    /// changes, and changes of glyph, ink or background.
    pub fn changes(&self, other: &Frame) -> (usize, usize) {
        let mut glyph = 0;
        let mut any = 0;
        for (c, r) in self.window() {
            let (a, b) = (self.cell(c, r), other.cell(c, r));
            glyph += usize::from(a.glyph != b.glyph);
            any += usize::from(a != b);
        }
        (glyph, any)
    }
}

fn read(s: &SceneSession, tex: &Tex, bytes: u32) -> Vec<u8> {
    read_texture(
        &s.ctx.device,
        &s.ctx.queue,
        &tex.texture,
        tex.size.0,
        tex.size.1,
        bytes,
    )
    .expect("readback")
}

/// Reads the last frame's cell planes, reference positions and materials.
pub fn frame(s: &SceneSession, camera: &GridCamera) -> Frame {
    let t = s.renderer.targets().expect("a frame was drawn");
    let (w, h) = (t.cell_fg.size.0 as usize, t.cell_fg.size.1 as usize);
    let posf = floats(&read(s, &t.pos, 16));
    let mut pos = Vec::with_capacity(w * h);
    let mut material = Vec::with_capacity(w * h);
    for i in 0..w * h {
        let flags = posf[i * 4 + 3];
        let covered = flags >= 0.5;
        pos.push(([posf[i * 4], posf[i * 4 + 1], posf[i * 4 + 2]], covered));
        material.push(if covered {
            (((flags + 0.5) as u32 - 1) >> 7 & 255) as u8
        } else {
            0
        });
    }
    Frame {
        w,
        h,
        fg: read(s, &t.cell_fg, 4),
        bg: read(s, &t.cell_bg, 4),
        pos,
        material,
        zones: {
            let (a, b) = s.renderer.cell_stage().smoothed().expect("smoothed zones");
            let mut z = read(s, a, 8);
            z.extend_from_slice(&read(s, b, 8));
            z
        },
        camera: *camera,
    }
}
