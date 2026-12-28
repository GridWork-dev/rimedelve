// UI pass: the UI layer drawn over the world, opaque, at an integer scale.
//
// One fullscreen triangle, one fragment shader, no compute and no storage buffers. Each pixel
// finds its UI cell, reads the cell's slot and colours from two cols x rows textures, and looks
// the tile's pixel up in the UI atlas (a one-channel texture of tiles, each 6 by 12 pixels, with
// tiles_per_row tiles to a row). It draws exactly what `rimedelve_ui::rasterise` draws (the CPU
// reference), and a clear cell (blank tile, black ink, black background) draws nothing, so the
// world shows through. A pixel outside the grid draws nothing either.

struct Params {
    cols: u32,
    rows: u32,
    tile_w: u32,         // tile size in tile pixels (6 by 12)
    tile_h: u32,
    scale: u32,          // target pixels per tile pixel (UI scale times display factor), at least 1
    tiles_per_row: u32,  // tiles in one row of the atlas texture
    off_x: u32,          // where the grid starts inside the target, in target pixels
    off_y: u32,
    tile_count: u32,     // tiles the current atlas holds; a slot at or past it draws blank
    pad0: u32,
    pad1: u32,
    pad2: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
// Per cell: r = slot low byte, g b a = ink rgb.
@group(0) @binding(1) var cell_ink: texture_2d<u32>;
// Per cell: r g b = background rgb, a = slot high byte.
@group(0) @binding(2) var cell_bg: texture_2d<u32>;
// The UI atlas: 255 where a tile pixel is inked, 0 elsewhere.
@group(0) @binding(3) var atlas: texture_2d<f32>;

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
        discard;
    }
    let local = pixel - vec2<u32>(params.off_x, params.off_y);
    let cell_px = vec2<u32>(params.tile_w * params.scale, params.tile_h * params.scale);
    let cell = local / cell_px;
    if (cell.x >= params.cols || cell.y >= params.rows) {
        discard;
    }

    let ink_data = textureLoad(cell_ink, vec2<i32>(cell), 0);
    let bg_data = textureLoad(cell_bg, vec2<i32>(cell), 0);
    let slot = ink_data.r | (bg_data.a << 8u);
    // A clear cell: blank tile, black ink, black background.
    if (slot == 0u && ink_data.g == 0u && ink_data.b == 0u && ink_data.a == 0u
        && bg_data.r == 0u && bg_data.g == 0u && bg_data.b == 0u) {
        discard;
    }

    // The tile pixel this target pixel repeats.
    let inside = (local % cell_px) / params.scale;
    let texel = vec2<u32>(
        (slot % params.tiles_per_row) * params.tile_w + inside.x,
        (slot / params.tiles_per_row) * params.tile_h + inside.y,
    );
    var on = 0.0;
    let atlas_size = textureDimensions(atlas);
    // A slot past the current atlas is blank, whatever an older atlas left in the texture.
    if (slot < params.tile_count && texel.x < atlas_size.x && texel.y < atlas_size.y) {
        on = textureLoad(atlas, vec2<i32>(texel), 0).r;
    }
    let ink = vec3<f32>(f32(ink_data.g), f32(ink_data.b), f32(ink_data.a)) / 255.0;
    let bg = vec3<f32>(f32(bg_data.r), f32(bg_data.g), f32(bg_data.b)) / 255.0;
    return vec4<f32>(select(bg, ink, on > 0.5), 1.0);
}
