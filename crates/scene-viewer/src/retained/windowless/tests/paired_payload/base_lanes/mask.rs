//! Byte-level oracle for the opaque 64×64 paired retained fixture.

const SIZE: usize = 64;
const RED: [u8; 4] = [255, 0, 0, 255];
const YELLOW: [u8; 4] = [255, 255, 0, 255];

#[derive(Debug, PartialEq, Eq)]
pub enum MaskError {
    Size,
    WrongUnderlay(usize, usize),
    WrongOutput(usize, usize),
}

/// Checks tightly packed top-first RGBA8 captures with the same base and portable quads.
pub fn check_mask(baseline: &[u8], measured: &[u8]) -> Result<usize, MaskError> {
    if baseline.len() != SIZE * SIZE * 4 || measured.len() != baseline.len() {
        return Err(MaskError::Size);
    }
    let mut changed = 0;
    for (i, (before, after)) in baseline
        .chunks_exact(4)
        .zip(measured.chunks_exact(4))
        .enumerate()
    {
        let (x, y) = (i % SIZE, i / SIZE);
        check_underlay(x, y, before)?;
        check_output(x, y, before, after)?;
        changed += usize::from(before != after);
    }
    Ok(changed)
}

fn check_underlay(x: usize, y: usize, before: &[u8]) -> Result<(), MaskError> {
    let underlay = if is_cover(x, y) {
        &YELLOW[..]
    } else if is_red_quad(x, y) {
        &RED[..]
    } else {
        before
    };
    if before != underlay {
        return Err(MaskError::WrongUnderlay(x, y));
    }
    Ok(())
}

fn check_output(x: usize, y: usize, before: &[u8], after: &[u8]) -> Result<(), MaskError> {
    let expected = if is_atlas(x, y) && !is_cover(x, y) {
        &YELLOW[..]
    } else {
        before
    };
    if after != expected {
        return Err(MaskError::WrongOutput(x, y));
    }
    Ok(())
}

fn is_cover(x: usize, y: usize) -> bool {
    (26..34).contains(&x) && (30..38).contains(&y)
}

fn is_red_quad(x: usize, y: usize) -> bool {
    (16..48).contains(&x) && (16..48).contains(&y)
}

fn is_atlas(x: usize, y: usize) -> bool {
    (20..28).contains(&x) && (36..44).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(image: &mut [u8], x: usize, y: usize, color: [u8; 4]) {
        let start = (y * SIZE + x) * 4;
        image[start..start + 4].copy_from_slice(&color);
    }

    fn images(base: [u8; 4]) -> (Vec<u8>, Vec<u8>) {
        let mut before = base.repeat(SIZE * SIZE);
        for y in 16..48 {
            for x in 16..48 {
                set(&mut before, x, y, RED);
            }
        }
        for y in 30..38 {
            for x in 26..34 {
                set(&mut before, x, y, YELLOW);
            }
        }
        let mut after = before.clone();
        for (y, x_end) in [
            (36, 26),
            (37, 26),
            (38, 28),
            (39, 28),
            (40, 28),
            (41, 28),
            (42, 28),
            (43, 28),
        ] {
            for x in 20..x_end {
                set(&mut after, x, y, YELLOW);
            }
        }
        (before, after)
    }

    #[test]
    fn exactly_sixty_changes_for_each_base() {
        for base in [[7, 31, 66, 255], [255, 255, 0, 255]] {
            let (before, after) = images(base);
            assert_eq!(check_mask(&before, &after), Ok(60));
        }
    }

    #[test]
    fn omitted_or_shifted_edge_near_two_matching_taps() {
        let (before, after) = images([7, 31, 66, 255]);
        for (x, y) in [(20, 36), (27, 43), (28, 43), (27, 44)] {
            let mut wrong = after.clone();
            set(
                &mut wrong,
                x,
                y,
                if x == 28 || y == 44 { YELLOW } else { RED },
            );
            assert_eq!(
                check_mask(&before, &wrong),
                Err(MaskError::WrongOutput(x, y))
            );
        }
    }

    #[test]
    fn omitting_the_atlas_fails() {
        let (before, _) = images([7, 31, 66, 255]);
        assert_eq!(
            check_mask(&before, &before),
            Err(MaskError::WrongOutput(20, 36))
        );
    }

    #[test]
    fn equal_pixel_change_counts_do_not_validate_the_mask() {
        let (before, mut wrong) = images([7, 31, 66, 255]);
        set(&mut wrong, 20, 36, RED);
        set(&mut wrong, 20, 44, YELLOW);
        let changed = before
            .chunks_exact(4)
            .zip(wrong.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(changed, 60);
        assert_eq!(
            check_mask(&before, &wrong),
            Err(MaskError::WrongOutput(20, 36))
        );
    }

    #[test]
    fn checks_the_baseline_and_preserves_the_cover() {
        let (mut before, mut after) = images([7, 31, 66, 255]);
        set(&mut after, 26, 36, RED);
        assert_eq!(
            check_mask(&before, &after),
            Err(MaskError::WrongOutput(26, 36))
        );
        set(&mut before, 20, 36, YELLOW);
        assert_eq!(
            check_mask(&before, &after),
            Err(MaskError::WrongUnderlay(20, 36))
        );
    }

    #[test]
    fn rejects_an_unexpected_change_outside_ui_including_alpha() {
        let (before, mut after) = images([7, 31, 66, 255]);
        set(&mut after, 63, 63, [7, 31, 66, 254]);
        assert_eq!(
            check_mask(&before, &after),
            Err(MaskError::WrongOutput(63, 63))
        );
    }

    #[test]
    fn rejects_trailing_and_short_payloads() {
        let (before, mut after) = images([7, 31, 66, 255]);
        assert_eq!(
            check_mask(&before[..before.len() - 1], &after),
            Err(MaskError::Size)
        );
        after.push(0);
        assert_eq!(check_mask(&before, &after), Err(MaskError::Size));
    }
}
