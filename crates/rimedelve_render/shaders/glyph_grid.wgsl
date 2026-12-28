// Glyph grid pass: one fullscreen triangle, one fragment shader.
//
// Each pixel finds its character cell, reads that cell's glyph and colours from
// two cols x rows textures, and looks the glyph's pixel up in a glyph atlas laid
// out as a grid atlas_cols glyphs wide. No compute, no storage buffers:
// textures and one small uniform only.

struct Params {
    cols: u32,
    rows: u32,
    cell_w: u32,  // cell size in pixels, at least 1
    cell_h: u32,
    atlas_cols: u32,  // glyphs per atlas row
    off_x: u32,   // where the grid starts inside the target, in target pixels
    off_y: u32,
    pad: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
// Per cell: r = glyph low byte, g b a = foreground rgb.
@group(0) @binding(1) var cell_fg: texture_2d<u32>;
// Per cell: r g b = background rgb, a = glyph high byte.
@group(0) @binding(2) var cell_bg: texture_2d<u32>;
// The glyph atlas: atlas_cols glyphs per row, each cell_w x cell_h, 255 where
// inked and 0 elsewhere.
@group(0) @binding(3) var atlas: texture_2d<f32>;

// Palette background (#0b1016), used outside the grid.
const BACKGROUND: vec3<f32> = vec3<f32>(11.0 / 255.0, 16.0 / 255.0, 22.0 / 255.0);

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // One triangle that covers the whole target: (-1,-1), (3,-1), (-1,3).
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(corners[index], 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(u32(frag.x), u32(frag.y));
    if (pixel.x < params.off_x || pixel.y < params.off_y) {
        return vec4<f32>(BACKGROUND, 1.0);
    }
    // Pixel position inside the grid.
    let local = pixel - vec2<u32>(params.off_x, params.off_y);
    let cell_size = vec2<u32>(params.cell_w, params.cell_h);
    let cell = local / cell_size;
    if (cell.x >= params.cols || cell.y >= params.rows) {
        return vec4<f32>(BACKGROUND, 1.0);
    }

    let fg_data = textureLoad(cell_fg, vec2<i32>(cell), 0);
    let bg_data = textureLoad(cell_bg, vec2<i32>(cell), 0);
    let inside = local % cell_size;
    let glyph = fg_data.r | (bg_data.a << 8u);
    // A glyph past the atlas samples as empty.
    let texel = vec2<u32>(
        (glyph % params.atlas_cols) * params.cell_w + inside.x,
        (glyph / params.atlas_cols) * params.cell_h + inside.y,
    );
    let atlas_size = textureDimensions(atlas);
    var ink = 0.0;
    if (texel.x < atlas_size.x && texel.y < atlas_size.y) {
        ink = textureLoad(atlas, vec2<i32>(texel), 0).r;
    }

    let fg = vec3<f32>(f32(fg_data.g), f32(fg_data.b), f32(fg_data.a)) / 255.0;
    let bg = vec3<f32>(f32(bg_data.r), f32(bg_data.g), f32(bg_data.b)) / 255.0;
    return vec4<f32>(select(bg, fg, ink > 0.5), 1.0);
}
