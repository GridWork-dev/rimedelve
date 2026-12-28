//! GPU readback helpers for screenshots and the GPU tests: copy a 2D texture to the CPU and wait.
//! Native only (the browser cannot block on a map).

/// Copies the first mip of `texture` (`width x height`, `bytes_per_texel` a texel) to the CPU
/// as tightly packed rows. Waits for the GPU.
pub fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    bytes_per_texel: u32,
) -> Result<Vec<u8>, String> {
    read_layer(
        device,
        queue,
        texture,
        (0, wgpu::TextureAspect::All),
        (width, height),
        bytes_per_texel,
    )
}

/// Like [`read_texture`] for one array layer and one aspect (a cube's face, or a depth texture's
/// depth: `Depth32Float` is 4 bytes a texel).
pub fn read_layer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    (layer, aspect): (u32, wgpu::TextureAspect),
    (width, height): (u32, u32),
    bytes_per_texel: u32,
) -> Result<Vec<u8>, String> {
    let unpadded = width * bytes_per_texel;
    let padded = unpadded.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("readback"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| format!("poll: {e}"))?;
    rx.recv()
        .map_err(|e| format!("map channel: {e}"))?
        .map_err(|e| format!("map: {e}"))?;
    let mut out = Vec::with_capacity((unpadded * height) as usize);
    {
        let mapped = slice
            .get_mapped_range()
            .map_err(|e| format!("mapped range: {e}"))?;
        for row in mapped.chunks(padded as usize).take(height as usize) {
            out.extend_from_slice(row.get(..unpadded as usize).unwrap_or(row));
        }
    }
    staging.unmap();
    Ok(out)
}

/// A half-precision float as `f32` (for `Rgba16Float` readbacks).
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((bits >> 10) & 0x1f);
    let frac = f32::from(bits & 0x3ff);
    match exp {
        0 => sign * frac * 2.0_f32.powi(-24),
        31 => {
            if frac == 0.0 {
                sign * f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => sign * (1.0 + frac / 1024.0) * 2.0_f32.powi(exp - 15),
    }
}

/// Little-endian half floats of a byte slice, as `f32`s ([`f16_to_f32`]).
pub fn halves(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(2)
        .map(|c| f16_to_f32(u16::from_le_bytes([c[0], c[1]])))
        .collect()
}

/// Little-endian `f32`s of a byte slice.
pub fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_convert_exactly() {
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x3800), 0.5);
        assert_eq!(f16_to_f32(0x7bff), 65504.0);
        assert!(f16_to_f32(0x7c00).is_infinite());
        assert!(f16_to_f32(0x7e00).is_nan());
        // the smallest subnormal
        assert_eq!(f16_to_f32(0x0001), 2.0_f32.powi(-24));
    }

    #[test]
    fn byte_slices_decode_in_little_endian() {
        assert_eq!(floats(&1.5_f32.to_le_bytes()), vec![1.5]);
        assert_eq!(halves(&[0x00, 0x3c, 0x00, 0xc0]), vec![1.0, -2.0]);
        assert!(floats(&[1, 2, 3]).is_empty(), "a partial float is dropped");
    }
}
