use wgpu::TextureFormat;
use worldrunner_render_scene::offscreen::RgbaImage;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Format,
    Footprint,
    Length { expected: usize, actual: usize },
}

/// Normalize raw bytes after the map has independently been joined to the witnessed copy.
pub fn decode(
    format: TextureFormat,
    [width, height]: [u32; 2],
    pitch: u32,
    raw: &[u8],
) -> Result<Vec<u8>, Error> {
    let swizzle = match format {
        TextureFormat::Rgba8UnormSrgb => false,
        TextureFormat::Bgra8UnormSrgb => true,
        _ => return Err(Error::Format),
    };
    if width == 0 || height == 0 {
        return Err(Error::Footprint);
    }
    let alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let row = width.checked_mul(4).ok_or(Error::Footprint)?;
    let expected_pitch = row
        .div_ceil(alignment)
        .checked_mul(alignment)
        .ok_or(Error::Footprint)?;
    if pitch != expected_pitch {
        return Err(Error::Footprint);
    }
    let expected =
        usize::try_from(u64::from(pitch) * u64::from(height)).map_err(|_| Error::Footprint)?;
    if raw.len() != expected {
        return Err(Error::Length {
            expected,
            actual: raw.len(),
        });
    }
    let row = usize::try_from(row).map_err(|_| Error::Footprint)?;
    let mut rgba = worldrunner_render_post::unpad_rows(pitch, row, height, raw)
        .map_err(|_| Error::Footprint)?;
    if swizzle {
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
    }
    Ok(rgba)
}

#[derive(Debug, PartialEq, Eq)]
pub enum DeliveryError {
    Raw(Error),
    Viewport,
    Length { expected: usize, actual: usize },
    Pixel { x: usize, y: usize },
}

/// Compare raw terminal bytes with the borrowed stock image after the slot/map identity join.
pub fn check_delivery(
    format: TextureFormat,
    extent: [u32; 2],
    pitch: u32,
    raw: &[u8],
    delivered: &RgbaImage,
) -> Result<(), DeliveryError> {
    let rgba = decode(format, extent, pitch, raw).map_err(DeliveryError::Raw)?;
    if [delivered.viewport.width, delivered.viewport.height] != extent {
        return Err(DeliveryError::Viewport);
    }
    let actual = delivered.pixels.len();
    if actual != rgba.len() {
        return Err(DeliveryError::Length {
            expected: rgba.len(),
            actual,
        });
    }
    if let Some(i) = rgba
        .chunks_exact(4)
        .zip(delivered.pixels.chunks_exact(4))
        .position(|(expected, actual)| expected != actual)
    {
        let width = extent[0] as usize;
        return Err(DeliveryError::Pixel {
            x: i % width,
            y: i / width,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_render_scene::Viewport;

    const RGBA: TextureFormat = TextureFormat::Rgba8UnormSrgb;
    const BGRA: TextureFormat = TextureFormat::Bgra8UnormSrgb;
    const SIZE: [u32; 2] = [13, 7];
    const PITCH: u32 = 256;
    const TOTAL: usize = 1792;

    fn lanes() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let mut rgba = vec![0xee; TOTAL];
        let mut bgra = vec![0xdd; TOTAL];
        let mut tight = Vec::new();
        for y in 0..7usize {
            for x in 0..13usize {
                let x_byte = u8::try_from(x).expect("fixture width fits in a byte");
                let y_byte = u8::try_from(y).expect("fixture height fits in a byte");
                let pixel = [22 + x_byte, 13 + y_byte, 151 - y_byte, 103 + x_byte];
                let [red, green, blue, alpha] = pixel;
                let pixel_offset = y * PITCH as usize + x * 4;
                rgba[pixel_offset..pixel_offset + 4].copy_from_slice(&pixel);
                bgra[pixel_offset..pixel_offset + 4].copy_from_slice(&[blue, green, red, alpha]);
                tight.extend_from_slice(&pixel);
            }
        }
        (rgba, bgra, tight)
    }

    #[test]
    fn rgba_keeps_display_transfer_alpha_and_top_first_rows() {
        let (rgba, _, expected) = lanes();
        assert_eq!(decode(RGBA, SIZE, PITCH, &rgba), Ok(expected));
    }

    #[test]
    fn bgra_changes_channel_order_only() {
        let (_, bgra, expected) = lanes();
        assert_eq!(decode(BGRA, SIZE, PITCH, &bgra), Ok(expected));
    }

    #[test]
    fn extra_tail_is_rejected_even_though_stock_unpad_accepts_it() {
        let (mut rgba, _, _) = lanes();
        rgba.resize(TOTAL + 32, 0xfe);
        assert_eq!(
            decode(RGBA, SIZE, PITCH, &rgba),
            Err(Error::Length {
                expected: TOTAL,
                actual: TOTAL + 32
            })
        );
    }

    #[test]
    fn incomplete_final_padding_is_rejected() {
        let (rgba, _, _) = lanes();
        assert_eq!(
            decode(RGBA, SIZE, PITCH, &rgba[..1588]),
            Err(Error::Length {
                expected: TOTAL,
                actual: 1588
            })
        );
    }

    #[test]
    fn wrong_pitch_is_rejected_even_with_matching_raw_length() {
        assert_eq!(
            decode(RGBA, SIZE, 512, &vec![0; 3584]),
            Err(Error::Footprint)
        );
    }

    #[test]
    fn non_srgb_is_not_a_plain_display_lane() {
        let (rgba, _, _) = lanes();
        assert_eq!(
            decode(TextureFormat::Rgba8Unorm, SIZE, PITCH, &rgba),
            Err(Error::Format)
        );
    }

    #[test]
    fn zero_width_or_height_is_rejected() {
        assert_eq!(
            decode(RGBA, [0, 7], PITCH, &vec![0; TOTAL]),
            Err(Error::Footprint)
        );
        assert_eq!(decode(RGBA, [13, 0], PITCH, &[]), Err(Error::Footprint));
    }

    #[test]
    fn geometry_overflow_is_rejected_before_touching_raw_bytes() {
        assert_eq!(
            decode(RGBA, [u32::MAX, 7], PITCH, &[]),
            Err(Error::Footprint)
        );
    }

    fn image(pixels: Vec<u8>) -> RgbaImage {
        let [width, height] = SIZE;
        RgbaImage {
            viewport: Viewport { width, height },
            pixels,
        }
    }

    #[test]
    fn terminal_raw_rgba_and_bgra_match_the_same_delivered_rgba() {
        let (rgba, bgra, tight) = lanes();
        let delivered = image(tight);
        assert_eq!(check_delivery(RGBA, SIZE, PITCH, &rgba, &delivered), Ok(()));
        assert_eq!(check_delivery(BGRA, SIZE, PITCH, &bgra, &delivered), Ok(()));
    }

    #[test]
    fn terminal_delivery_rejects_a_transposed_equal_area_viewport() {
        let (rgba, _, tight) = lanes();
        let mut wrong = image(tight);
        wrong.viewport = Viewport {
            width: 7,
            height: 13,
        };
        assert_eq!(
            check_delivery(RGBA, SIZE, PITCH, &rgba, &wrong),
            Err(DeliveryError::Viewport)
        );
    }

    #[test]
    fn terminal_delivery_rejects_a_short_or_long_tight_image() {
        let (rgba, _, tight) = lanes();
        for actual in [tight.len() - 1, tight.len() + 1] {
            let mut wrong = tight.clone();
            wrong.resize(actual, 0);
            assert_eq!(
                check_delivery(RGBA, SIZE, PITCH, &rgba, &image(wrong)),
                Err(DeliveryError::Length {
                    expected: tight.len(),
                    actual
                })
            );
        }
    }

    #[test]
    fn terminal_delivery_checks_alpha_at_the_last_pixel() {
        let (_, bgra, mut tight) = lanes();
        *tight.last_mut().unwrap() ^= 1;
        assert_eq!(
            check_delivery(BGRA, SIZE, PITCH, &bgra, &image(tight)),
            Err(DeliveryError::Pixel { x: 12, y: 6 })
        );
    }

    #[test]
    fn terminal_delivery_rejects_matching_payload_with_missing_padding() {
        let (rgba, _, tight) = lanes();
        assert_eq!(
            check_delivery(RGBA, SIZE, PITCH, &rgba[..1588], &image(tight)),
            Err(DeliveryError::Raw(Error::Length {
                expected: TOTAL,
                actual: 1588
            }))
        );
    }
}
