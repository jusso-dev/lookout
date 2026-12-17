//! Pure-Rust pixel diff, perceptual dHash, and highlighted diff PNG builder (#99).

use std::io::Cursor;

/// Maximum pixels decoded per image (e.g. 3840 * 16000 ≈ 61.4M pixels) to bound memory.
pub const MAX_IMAGE_PIXELS: u64 = 64_000_000;

/// Per-channel delta (0..=255) ignored as subpixel anti-aliasing / compression noise.
pub const CHANNEL_TOLERANCE: u8 = 12;

#[derive(Debug, thiserror::Error)]
pub enum DiffError {
    #[error("could not decode PNG image: {0}")]
    Decode(#[from] png::DecodingError),
    #[error("could not encode diff PNG image: {0}")]
    Encode(#[from] png::EncodingError),
    #[error("image dimensions {width}x{height} are invalid or exceed safety limit")]
    InvalidDimensions { width: u32, height: u32 },
}

/// Decoded RGBA8 image buffer.
#[derive(Debug, Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Output of comparing two screenshots.
#[derive(Debug, Clone)]
pub struct VisualDiff {
    pub width: u32,
    pub height: u32,
    pub total_pixels: u64,
    pub changed_pixels: u64,
    /// Percentage of changed pixels in `0.0..=100.0`.
    pub change_pct: f32,
    /// Hamming distance (0..=64) between the 64-bit perceptual difference hashes.
    pub dhash_distance: u32,
    /// Highlighted PNG image showing changed pixels over a dimmed context layer.
    pub diff_png: Vec<u8>,
}

/// Decode a PNG byte slice into an RGBA8 [`RgbaImage`].
pub fn decode_png_rgba(bytes: &[u8]) -> Result<RgbaImage, DiffError> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    let pixels = u64::from(width) * u64::from(height);
    if width == 0 || height == 0 || pixels > MAX_IMAGE_PIXELS {
        return Err(DiffError::InvalidDimensions { width, height });
    }
    let buf_size = reader
        .output_buffer_size()
        .ok_or(DiffError::InvalidDimensions { width, height })?;
    let mut raw = vec![0u8; buf_size];
    let frame = reader.next_frame(&mut raw)?;
    let frame_bytes = &raw[..frame.buffer_size()];

    let expected_rgba = (width as usize) * (height as usize) * 4;
    let data = match frame.color_type {
        png::ColorType::Rgba => {
            if frame_bytes.len() < expected_rgba {
                return Err(DiffError::InvalidDimensions { width, height });
            }
            frame_bytes[..expected_rgba].to_vec()
        }
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(expected_rgba);
            for &[r, g, b] in frame_bytes.as_chunks::<3>().0 {
                out.extend_from_slice(&[r, g, b, 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(expected_rgba);
            for &[g, a] in frame_bytes.as_chunks::<2>().0 {
                out.extend_from_slice(&[g, g, g, a]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(expected_rgba);
            for &g in frame_bytes {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        png::ColorType::Indexed => {
            // EXPAND converts Indexed to RGB/RGBA; this arm is defensive.
            return Err(DiffError::InvalidDimensions { width, height });
        }
    };
    if data.len() != expected_rgba {
        return Err(DiffError::InvalidDimensions { width, height });
    }
    Ok(RgbaImage {
        width,
        height,
        data,
    })
}

/// Encode an RGBA8 image into PNG bytes.
pub fn encode_png_rgba(img: &RgbaImage) -> Result<Vec<u8>, DiffError> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, img.width, img.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&img.data)?;
    }
    Ok(out)
}

/// Compare two PNG screenshots and produce a [`VisualDiff`].
///
/// Pixels outside the overlapping region (when image dimensions differ) count
/// as changed. Unchanged pixels are rendered as a dimmed greyscale version of
/// `after` for spatial context; changed pixels are highlighted in vivid red.
pub fn compare_pngs(before_png: &[u8], after_png: &[u8]) -> Result<VisualDiff, DiffError> {
    compare_pngs_with_tolerance(before_png, after_png, CHANNEL_TOLERANCE)
}

pub fn compare_pngs_with_tolerance(
    before_png: &[u8],
    after_png: &[u8],
    tolerance: u8,
) -> Result<VisualDiff, DiffError> {
    let before = decode_png_rgba(before_png)?;
    let after = decode_png_rgba(after_png)?;

    let width = before.width.max(after.width);
    let height = before.height.max(after.height);
    let total_pixels = u64::from(width) * u64::from(height);
    if total_pixels == 0 || total_pixels > MAX_IMAGE_PIXELS {
        return Err(DiffError::InvalidDimensions { width, height });
    }

    let mut diff_data = vec![0u8; (total_pixels as usize) * 4];
    let mut changed_pixels = 0u64;

    for y in 0..height {
        for x in 0..width {
            let out_idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
            let in_before = x < before.width && y < before.height;
            let in_after = x < after.width && y < after.height;

            if in_before && in_after {
                let b_idx = ((y as usize) * (before.width as usize) + (x as usize)) * 4;
                let a_idx = ((y as usize) * (after.width as usize) + (x as usize)) * 4;
                let b = &before.data[b_idx..b_idx + 4];
                let a = &after.data[a_idx..a_idx + 4];

                let diff = b[0].abs_diff(a[0]) > tolerance
                    || b[1].abs_diff(a[1]) > tolerance
                    || b[2].abs_diff(a[2]) > tolerance
                    || b[3].abs_diff(a[3]) > tolerance;

                if diff {
                    changed_pixels += 1;
                    // Vivid highlight for changed pixels.
                    diff_data[out_idx] = 239;
                    diff_data[out_idx + 1] = 35;
                    diff_data[out_idx + 2] = 60;
                    diff_data[out_idx + 3] = 255;
                } else {
                    // Dimmed greyscale context so operators can locate changes.
                    let lum = ((u16::from(a[0]) * 77
                        + u16::from(a[1]) * 150
                        + u16::from(a[2]) * 29)
                        >> 8) as u8;
                    let faded = 200u8.saturating_add(lum / 5);
                    diff_data[out_idx] = faded;
                    diff_data[out_idx + 1] = faded;
                    diff_data[out_idx + 2] = faded;
                    diff_data[out_idx + 3] = 255;
                }
            } else {
                // Out-of-bounds area caused by viewport/page height change.
                changed_pixels += 1;
                diff_data[out_idx] = 245;
                diff_data[out_idx + 1] = 158;
                diff_data[out_idx + 2] = 11;
                diff_data[out_idx + 3] = 255;
            }
        }
    }

    let change_pct = ((changed_pixels as f64 / total_pixels as f64) * 100.0) as f32;
    let dhash_distance = hamming_distance(dhash_64(&before), dhash_64(&after));
    let diff_png = encode_png_rgba(&RgbaImage {
        width,
        height,
        data: diff_data,
    })?;

    Ok(VisualDiff {
        width,
        height,
        total_pixels,
        changed_pixels,
        change_pct,
        dhash_distance,
        diff_png,
    })
}

/// Compute a 64-bit perceptual difference hash (dHash) over a 9x8 downsampled
/// luminance grid. Robust to minor scaling/compression noise.
pub fn dhash_64(img: &RgbaImage) -> u64 {
    let mut grid = [0u16; 9 * 8];
    for gy in 0..8usize {
        let y0 = (gy * img.height as usize) / 8;
        let y1 = (((gy + 1) * img.height as usize) / 8)
            .max(y0 + 1)
            .min(img.height as usize);
        for gx in 0..9usize {
            let x0 = (gx * img.width as usize) / 9;
            let x1 = (((gx + 1) * img.width as usize) / 9)
                .max(x0 + 1)
                .min(img.width as usize);
            let mut sum = 0u64;
            let mut count = 0u64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let idx = (y * img.width as usize + x) * 4;
                    let r = u64::from(img.data[idx]);
                    let g = u64::from(img.data[idx + 1]);
                    let b = u64::from(img.data[idx + 2]);
                    sum += (r * 77 + g * 150 + b * 29) >> 8;
                    count += 1;
                }
            }
            grid[gy * 9 + gx] = sum.checked_div(count).unwrap_or(0) as u16;
        }
    }

    let mut hash = 0u64;
    let mut bit = 0u32;
    for gy in 0..8usize {
        for gx in 0..8usize {
            if grid[gy * 9 + gx] > grid[gy * 9 + gx + 1] {
                hash |= 1u64 << bit;
            }
            bit += 1;
        }
    }
    hash
}

pub fn hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut data = Vec::with_capacity((width as usize) * (height as usize) * 4);
        for _ in 0..(width * height) {
            data.extend_from_slice(&rgba);
        }
        encode_png_rgba(&RgbaImage {
            width,
            height,
            data,
        })
        .unwrap()
    }

    fn png_with_rect(
        width: u32,
        height: u32,
        bg: [u8; 4],
        rect: (u32, u32, u32, u32),
        fg: [u8; 4],
    ) -> Vec<u8> {
        let mut data = Vec::with_capacity((width as usize) * (height as usize) * 4);
        for y in 0..height {
            for x in 0..width {
                let in_rect =
                    x >= rect.0 && x < rect.0 + rect.2 && y >= rect.1 && y < rect.1 + rect.3;
                data.extend_from_slice(if in_rect { &fg } else { &bg });
            }
        }
        encode_png_rgba(&RgbaImage {
            width,
            height,
            data,
        })
        .unwrap()
    }

    #[test]
    fn identical_images_produce_zero_diff() {
        let a = solid_png(40, 20, [240, 240, 240, 255]);
        let res = compare_pngs(&a, &a).unwrap();
        assert_eq!(res.changed_pixels, 0);
        assert_eq!(res.change_pct, 0.0);
        assert_eq!(res.dhash_distance, 0);
        assert_eq!(res.width, 40);
        assert_eq!(res.height, 20);
        // Output diff image decodes cleanly back to RGBA.
        let decoded = decode_png_rgba(&res.diff_png).unwrap();
        assert_eq!(decoded.width, 40);
        assert_eq!(decoded.height, 20);
    }

    #[test]
    fn minor_antialias_shift_within_tolerance_is_suppressed() {
        let a = solid_png(50, 50, [100, 100, 100, 255]);
        let b = solid_png(50, 50, [105, 98, 103, 255]);
        let res = compare_pngs(&a, &b).unwrap();
        assert_eq!(res.changed_pixels, 0);
        assert_eq!(res.change_pct, 0.0);
    }

    #[test]
    fn quarter_region_change_measures_exact_percentage_and_highlights_diff() {
        let before = solid_png(100, 100, [255, 255, 255, 255]);
        // 50x50 = 2500 / 10000 = 25.0%
        let after = png_with_rect(
            100,
            100,
            [255, 255, 255, 255],
            (25, 0, 50, 50),
            [10, 10, 10, 255],
        );
        let res = compare_pngs(&before, &after).unwrap();
        assert_eq!(res.changed_pixels, 2500);
        assert!(
            (res.change_pct - 25.0).abs() < 0.01,
            "got {}",
            res.change_pct
        );
        assert!(
            res.dhash_distance > 0,
            "perceptual hash should detect block change"
        );

        let diff_img = decode_png_rgba(&res.diff_png).unwrap();
        // Pixel (30, 5) is inside changed rect -> highlight red [239, 35, 60, 255]
        let changed_idx = (5 * 100 + 30) * 4;
        assert_eq!(
            &diff_img.data[changed_idx..changed_idx + 4],
            &[239, 35, 60, 255]
        );
        // Pixel (5, 75) is unchanged -> greyscale
        let unchanged_idx = (75 * 100 + 5) * 4;
        assert_eq!(
            diff_img.data[unchanged_idx],
            diff_img.data[unchanged_idx + 1]
        );
    }

    #[test]
    fn small_pixel_shift_below_watch_threshold_is_suppressed() {
        let before = solid_png(100, 100, [255, 255, 255, 255]);
        // 5x5 = 25 pixels = 0.25%, below default 1.0% threshold.
        let after = png_with_rect(
            100,
            100,
            [255, 255, 255, 255],
            (10, 10, 5, 5),
            [0, 0, 0, 255],
        );
        let res = compare_pngs(&before, &after).unwrap();
        assert!((res.change_pct - 0.25).abs() < 0.01);
        assert!(res.change_pct < 1.0);
    }

    #[test]
    fn dimension_growth_counts_added_area_as_changed() {
        let before = solid_png(20, 20, [255, 255, 255, 255]);
        let after = solid_png(20, 40, [255, 255, 255, 255]);
        let res = compare_pngs(&before, &after).unwrap();
        assert_eq!(res.width, 20);
        assert_eq!(res.height, 40);
        assert_eq!(res.changed_pixels, 400);
        assert!((res.change_pct - 50.0).abs() < 0.01);
    }

    #[test]
    fn invalid_png_returns_error() {
        assert!(compare_pngs(b"not a png", b"still not").is_err());
    }
}
