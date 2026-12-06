//! Raw map oracle for the 8×8 clear/store fixture, after physical copy/map attestation.

const SIZE: usize = 8;
const PITCH: usize = 256;
const MAP_BYTES: usize = PITCH * SIZE;
const YELLOW: [u8; 4] = [255, 255, 0, 255];

#[derive(Debug, PartialEq, Eq)]
pub enum MapError {
    Length(usize),
    Pixel { x: usize, y: usize, actual: [u8; 4] },
}

pub fn check_opaque_atlas(raw: &[u8]) -> Result<(), MapError> {
    if raw.len() != MAP_BYTES {
        return Err(MapError::Length(raw.len()));
    }
    for (y, row) in raw.chunks_exact(PITCH).enumerate() {
        for (x, pixel) in row[..SIZE * 4].chunks_exact(4).enumerate() {
            let actual = <[u8; 4]>::try_from(pixel).expect("one RGBA8 texel");
            if actual != YELLOW {
                return Err(MapError::Pixel { x, y, actual });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yellow_with_nonpixel_padding() -> Vec<u8> {
        let mut raw = vec![0x57; MAP_BYTES];
        for y in 0..SIZE {
            for x in 0..SIZE {
                let at = PITCH * y + 4 * x;
                raw[at..at + 4].copy_from_slice(&YELLOW);
            }
        }
        raw
    }

    #[test]
    fn full_copy_matches_without_requiring_padding_values() {
        assert_eq!(check_opaque_atlas(&yellow_with_nonpixel_padding()), Ok(()));
    }

    #[test]
    fn rejects_short_final_padding_even_when_all_texels_are_present() {
        let raw = yellow_with_nonpixel_padding();
        let end = PITCH * (SIZE - 1) + SIZE * 4;
        assert_eq!(check_opaque_atlas(&raw[..end]), Err(MapError::Length(end)));
    }

    #[test]
    fn rejects_extra_tail_even_when_every_texel_matches() {
        let mut raw = yellow_with_nonpixel_padding();
        raw.extend_from_slice(&[0; 32]);
        assert_eq!(
            check_opaque_atlas(&raw),
            Err(MapError::Length(MAP_BYTES + 32))
        );
    }

    #[test]
    fn rejects_same_footprint_zero_map() {
        assert_eq!(
            check_opaque_atlas(&vec![0; MAP_BYTES]),
            Err(MapError::Pixel {
                x: 0,
                y: 0,
                actual: [0; 4]
            })
        );
    }

    #[test]
    fn checks_last_texel_and_alpha_even_if_display_footprint_would_hide_it() {
        let mut raw = yellow_with_nonpixel_padding();
        let [x, y] = [7, 7];
        raw[y * PITCH + x * 4 + 3] = 254;
        assert_eq!(
            check_opaque_atlas(&raw),
            Err(MapError::Pixel {
                x,
                y,
                actual: [255, 255, 0, 254]
            })
        );
    }
}
