//! Independent pixel oracle for each stock and retained capture lane.

const SIZE: usize = 64;
const BYTES: usize = SIZE * SIZE * 4;
const STOCK: [u8; 4] = [0, 0, 255, 255];
const RETAINED: [u8; 4] = [255, 255, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    StockBaselinePre,
    StockMeasuredPre,
    StockBaselineFinal,
    StockMeasuredFinal,
    RetainedBaselinePre,
    RetainedMeasuredPre,
    RetainedBaselineFinal,
    RetainedMeasuredFinal,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Size,
    Pixel {
        lane: Lane,
        x: usize,
        y: usize,
        expected: [u8; 4],
        actual: [u8; 4],
    },
}

impl Lane {
    fn base(self) -> [u8; 4] {
        match self {
            Self::StockBaselinePre
            | Self::StockMeasuredPre
            | Self::StockBaselineFinal
            | Self::StockMeasuredFinal => STOCK,
            Self::RetainedBaselinePre
            | Self::RetainedMeasuredPre
            | Self::RetainedBaselineFinal
            | Self::RetainedMeasuredFinal => RETAINED,
        }
    }

    fn has_scene(self) -> bool {
        matches!(
            self,
            Self::StockBaselineFinal
                | Self::StockMeasuredFinal
                | Self::RetainedBaselineFinal
                | Self::RetainedMeasuredFinal
        )
    }

    fn has_atlas(self) -> bool {
        matches!(self, Self::StockMeasuredFinal | Self::RetainedMeasuredFinal)
    }
}

fn is_cover(x: usize, y: usize) -> bool {
    (26..34).contains(&x) && (30..38).contains(&y)
}

fn is_atlas(x: usize, y: usize) -> bool {
    (20..28).contains(&x) && (36..44).contains(&y)
}

fn authored_pixel(lane: Lane, x: usize, y: usize) -> [u8; 4] {
    if lane.has_atlas() && is_atlas(x, y) && !is_cover(x, y) {
        RETAINED
    } else if lane.has_scene() && is_cover(x, y) {
        RETAINED
    } else if lane.has_scene() && (16..48).contains(&x) && (16..48).contains(&y) {
        RED
    } else {
        lane.base()
    }
}

/// Checks one tightly packed, top-first RGBA8 capture against its authored pixels.
pub fn check_lane(image: &[u8], lane: Lane) -> Result<usize, Error> {
    if image.len() != BYTES {
        return Err(Error::Size);
    }
    let mut changed = 0;
    for (index, actual) in image.chunks_exact(4).enumerate() {
        let (x, y) = (index % SIZE, index / SIZE);
        let expected = authored_pixel(lane, x, y);
        let actual = [actual[0], actual[1], actual[2], actual[3]];
        if actual != expected {
            return Err(Error::Pixel {
                lane,
                x,
                y,
                expected,
                actual,
            });
        }
        changed += usize::from(lane.has_atlas() && is_atlas(x, y) && !is_cover(x, y));
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::super::{Attempt, check_pair};
    use super::*;

    fn set(image: &mut [u8], x: usize, y: usize, color: [u8; 4]) {
        let offset = (y * SIZE + x) * 4;
        image[offset..offset + 4].copy_from_slice(&color);
    }

    fn fixture(base: [u8; 4]) -> [Vec<u8>; 4] {
        let pre = base.repeat(SIZE * SIZE);
        let mut baseline = pre.clone();
        for y in 16..48 {
            for x in 16..48 {
                set(&mut baseline, x, y, RED);
            }
        }
        for y in 30..38 {
            for x in 26..34 {
                set(&mut baseline, x, y, RETAINED);
            }
        }
        let mut measured = baseline.clone();
        for y in 36..44 {
            for x in 20..28 {
                if !(26..34).contains(&x) || !(30..38).contains(&y) {
                    set(&mut measured, x, y, RETAINED);
                }
            }
        }
        [pre.clone(), pre, baseline, measured]
    }

    fn attempt(images: &[Vec<u8>; 4]) -> Attempt<'_> {
        Attempt {
            baseline_pre: &images[0],
            measured_pre: &images[1],
            baseline_final: &images[2],
            measured_final: &images[3],
        }
    }

    fn assert_lanes(images: &[Vec<u8>; 4], retained: bool) {
        let lanes = if retained {
            [
                Lane::RetainedBaselinePre,
                Lane::RetainedMeasuredPre,
                Lane::RetainedBaselineFinal,
                Lane::RetainedMeasuredFinal,
            ]
        } else {
            [
                Lane::StockBaselinePre,
                Lane::StockMeasuredPre,
                Lane::StockBaselineFinal,
                Lane::StockMeasuredFinal,
            ]
        };
        for (index, lane) in lanes.into_iter().enumerate() {
            let changes = if index == 3 { 60 } else { 0 };
            assert_eq!(check_lane(&images[index], lane), Ok(changes));
        }
    }

    #[test]
    fn accepts_every_independently_authored_capture_lane() {
        let stock = fixture(STOCK);
        let retained = fixture(RETAINED);
        assert_lanes(&stock, false);
        assert_lanes(&retained, true);
    }

    #[test]
    fn catches_shared_corruption_that_the_generic_pair_checker_allows() {
        let mut stock = fixture(STOCK);
        for image in &mut stock {
            set(image, 63, 63, [9, 8, 7, 255]);
        }
        let retained = fixture(RETAINED);
        assert_eq!(
            check_pair([attempt(&stock), attempt(&retained)], [STOCK, RETAINED]),
            Ok(())
        );
        assert_eq!(
            check_lane(&stock[0], Lane::StockBaselinePre),
            Err(Error::Pixel {
                lane: Lane::StockBaselinePre,
                x: 63,
                y: 63,
                expected: STOCK,
                actual: [9, 8, 7, 255],
            })
        );
    }

    #[test]
    fn catches_a_terminal_line_edge_error_at_the_exact_pixel() {
        let mut terminal = fixture(STOCK)[3].clone();
        set(&mut terminal, 27, 43, RED);
        assert_eq!(
            check_lane(&terminal, Lane::StockMeasuredFinal),
            Err(Error::Pixel {
                lane: Lane::StockMeasuredFinal,
                x: 27,
                y: 43,
                expected: RETAINED,
                actual: RED,
            })
        );
    }

    #[test]
    fn catches_alpha_corruption_even_when_rgb_matches() {
        let mut terminal = fixture(RETAINED)[3].clone();
        set(&mut terminal, 63, 63, [255, 255, 0, 254]);
        assert_eq!(
            check_lane(&terminal, Lane::RetainedMeasuredFinal),
            Err(Error::Pixel {
                lane: Lane::RetainedMeasuredFinal,
                x: 63,
                y: 63,
                expected: RETAINED,
                actual: [255, 255, 0, 254],
            })
        );
    }

    #[test]
    fn rejects_short_and_trailing_payloads_for_a_single_lane() {
        let image = fixture(STOCK)[0].clone();
        assert_eq!(
            check_lane(&image[..BYTES - 1], Lane::StockBaselinePre),
            Err(Error::Size)
        );
        let mut trailing = image;
        trailing.push(0);
        assert_eq!(
            check_lane(&trailing, Lane::StockBaselinePre),
            Err(Error::Size)
        );
    }
}
