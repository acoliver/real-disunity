//! Pixel checks for the two separately witnessed executor routes of the opaque fixture.

#[path = "base_lanes/authored.rs"]
pub(super) mod authored;
#[path = "base_lanes/mask.rs"]
mod mask;

const SIZE: usize = 64;
const BYTES: usize = SIZE * SIZE * 4;
pub(super) const YELLOW: [u8; 4] = [255, 255, 0, 255];

pub struct Attempt<'a> {
    pub baseline_pre: &'a [u8],
    pub measured_pre: &'a [u8],
    pub baseline_final: &'a [u8],
    pub measured_final: &'a [u8],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Size(usize),
    AmbiguousSentinels,
    WrongBase { route: usize, lane: usize },
    PreChanged { route: usize, x: usize, y: usize },
    WrongRetainedPre { x: usize, y: usize },
    PreLooksComposited { route: usize },
    Mask(usize, mask::MaskError),
    ExteriorChanged { route: usize, x: usize, y: usize },
}

/// Compare normalized top-first RGBA lanes, ordered stock then retained base.
/// The sentinels distinguish routes at (0, 0). The retained screen is a uniform yellow fill.
pub fn check_pair(pair: [Attempt<'_>; 2], sentinels: [[u8; 4]; 2]) -> Result<(), Error> {
    if sentinels[0] == sentinels[1] {
        return Err(Error::AmbiguousSentinels);
    }
    for (route, attempt) in pair.into_iter().enumerate() {
        check_attempt(route, &attempt, sentinels[route])?;
    }
    Ok(())
}

fn check_attempt(route: usize, attempt: &Attempt<'_>, sentinel: [u8; 4]) -> Result<(), Error> {
    let Attempt {
        baseline_pre,
        measured_pre,
        baseline_final,
        measured_final,
    } = *attempt;
    for (lane, image) in [baseline_pre, measured_pre, baseline_final, measured_final]
        .into_iter()
        .enumerate()
    {
        if image.len() != BYTES {
            return Err(Error::Size(route));
        }
        if image[..4] != sentinel {
            return Err(Error::WrongBase { route, lane });
        }
    }
    check_pre_lanes(route, baseline_pre, measured_pre)?;
    if route == 1 {
        check_retained_pre(baseline_pre)?;
    }
    check_control_tap(
        route,
        baseline_pre,
        measured_pre,
        baseline_final,
        measured_final,
    )?;
    mask::check_mask(baseline_final, measured_final).map_err(|err| Error::Mask(route, err))?;
    check_exterior(route, baseline_pre, baseline_final)
}

fn check_pre_lanes(route: usize, baseline_pre: &[u8], measured_pre: &[u8]) -> Result<(), Error> {
    if let Some(i) = baseline_pre
        .chunks_exact(4)
        .zip(measured_pre.chunks_exact(4))
        .position(|(a, b)| a != b)
    {
        return Err(Error::PreChanged {
            route,
            x: i % SIZE,
            y: i / SIZE,
        });
    }
    Ok(())
}

fn check_retained_pre(baseline_pre: &[u8]) -> Result<(), Error> {
    if let Some(i) = baseline_pre
        .chunks_exact(4)
        .position(|pixel| pixel != YELLOW)
    {
        return Err(Error::WrongRetainedPre {
            x: i % SIZE,
            y: i / SIZE,
        });
    }
    Ok(())
}

fn check_control_tap(
    route: usize,
    baseline_pre: &[u8],
    measured_pre: &[u8],
    baseline_final: &[u8],
    measured_final: &[u8],
) -> Result<(), Error> {
    // Stable red control outside the atlas footprint and the yellow cover.
    let tap = (36 * SIZE + 19) * 4;
    if baseline_pre[tap..tap + 4] == baseline_final[tap..tap + 4]
        || measured_pre[tap..tap + 4] == measured_final[tap..tap + 4]
    {
        return Err(Error::PreLooksComposited { route });
    }
    Ok(())
}

fn check_exterior(route: usize, baseline_pre: &[u8], baseline_final: &[u8]) -> Result<(), Error> {
    // The mask checks the change between terminal captures. Shared stray paint can cancel
    // in that comparison, so also compare the exterior to the pre-overlay base.
    for (i, (pre, final_pixel)) in baseline_pre
        .chunks_exact(4)
        .zip(baseline_final.chunks_exact(4))
        .enumerate()
    {
        let (x, y) = (i % SIZE, i / SIZE);
        if (!(16..48).contains(&x) || !(16..48).contains(&y)) && pre != final_pixel {
            return Err(Error::ExteriorChanged { route, x, y });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: [[u8; 4]; 2] = [[7, 31, 66, 255], YELLOW];
    const RED: [u8; 4] = [255, 0, 0, 255];

    fn set(image: &mut [u8], x: usize, y: usize, color: [u8; 4]) {
        let offset = (y * SIZE + x) * 4;
        image[offset..offset + 4].copy_from_slice(&color);
    }

    fn images(base: [u8; 4]) -> [Vec<u8>; 4] {
        let pre = base.repeat(SIZE * SIZE);
        let mut baseline = pre.clone();
        for y in 16..48 {
            for x in 16..48 {
                set(&mut baseline, x, y, RED);
            }
        }
        for y in 30..38 {
            for x in 26..34 {
                set(&mut baseline, x, y, YELLOW);
            }
        }
        let mut measured = baseline.clone();
        for y in 36..44 {
            for x in 20..if y < 38 { 26 } else { 28 } {
                set(&mut measured, x, y, YELLOW);
            }
        }
        [pre.clone(), pre, baseline, measured]
    }

    fn attempt(
        [baseline_pre, measured_pre, baseline_final, measured_final]: &[Vec<u8>; 4],
    ) -> Attempt<'_> {
        Attempt {
            baseline_pre,
            measured_pre,
            baseline_final,
            measured_final,
        }
    }

    fn test_pair(stock: &[Vec<u8>; 4], screen: &[Vec<u8>; 4]) -> Result<(), Error> {
        check_pair([attempt(stock), attempt(screen)], BASE)
    }

    #[test]
    fn accepts_the_exact_footprint_on_both_bases() {
        assert_eq!(test_pair(&images(BASE[0]), &images(BASE[1])), Ok(()));
    }

    #[test]
    fn identical_expected_sentinels_cannot_distinguish_routes() {
        assert_eq!(
            check_pair(
                [attempt(&images(BASE[0])), attempt(&images(BASE[0]))],
                [BASE[0]; 2]
            ),
            Err(Error::AmbiguousSentinels)
        );
    }

    #[test]
    fn equal_masks_on_wrong_base_fail() {
        assert_eq!(
            test_pair(&images(BASE[1]), &images(BASE[1])),
            Err(Error::WrongBase { route: 0, lane: 0 })
        );
    }

    #[test]
    fn pre_overlay_alpha_change_outside_mask_fails() {
        let mut stock = images(BASE[0]);
        set(&mut stock[1], 63, 63, [7, 31, 66, 254]);
        assert_eq!(
            test_pair(&stock, &images(BASE[1])),
            Err(Error::PreChanged {
                route: 0,
                x: 63,
                y: 63
            })
        );
    }

    #[test]
    fn after_overlay_copy_cannot_stand_in_for_both_pre_overlays() {
        let mut stock = images(BASE[0]);
        stock[0] = stock[2].clone();
        stock[1] = stock[2].clone();
        assert_eq!(
            test_pair(&stock, &images(BASE[1])),
            Err(Error::PreLooksComposited { route: 0 })
        );
    }

    #[test]
    fn checks_the_final_footprint_after_a_correct_pre_overlay() {
        let mut screen = images(BASE[1]);
        set(&mut screen[3], 20, 36, RED);
        assert_eq!(
            test_pair(&images(BASE[0]), &screen),
            Err(Error::Mask(1, mask::MaskError::WrongOutput(20, 36)))
        );
    }

    #[test]
    fn rejects_trailing_pre_overlay_bytes() {
        let mut screen = images(BASE[1]);
        screen[0].push(0);
        assert_eq!(test_pair(&images(BASE[0]), &screen), Err(Error::Size(1)));
    }

    #[test]
    fn identical_extra_paint_on_both_final_stock_captures_fails() {
        let mut stock = images(BASE[0]);
        for image in &mut stock[2..] {
            set(image, 15, 16, RED);
        }
        assert_eq!(
            test_pair(&stock, &images(BASE[1])),
            Err(Error::ExteriorChanged {
                route: 0,
                x: 15,
                y: 16
            }),
        );
    }

    #[test]
    fn identical_extra_alpha_on_both_final_retained_captures_fails() {
        let mut screen = images(BASE[1]);
        for image in &mut screen[2..] {
            set(image, 48, 47, [255, 255, 0, 254]);
        }
        assert_eq!(
            test_pair(&images(BASE[0]), &screen),
            Err(Error::ExteriorChanged {
                route: 1,
                x: 48,
                y: 47
            }),
        );
    }

    #[test]
    fn a_shared_nonuniform_exterior_is_allowed() {
        let mut stock = images(BASE[0]);
        for image in &mut stock {
            set(image, 15, 16, [30, 11, 28, 255]);
        }
        assert_eq!(test_pair(&stock, &images(BASE[1])), Ok(()));
    }

    #[test]
    fn shared_retained_pre_overlay_paint_inside_the_atlas_footprint_fails() {
        let mut screen = images(BASE[1]);
        for image in &mut screen[..2] {
            set(image, 22, 39, RED);
        }
        assert_eq!(
            test_pair(&images(BASE[0]), &screen),
            Err(Error::WrongRetainedPre { x: 22, y: 39 })
        );
    }

    #[test]
    fn late_retained_pre_overlay_copies_missing_only_the_control_tap_fail() {
        let mut screen = images(BASE[1]);
        let mut late = screen[2].clone();
        set(&mut late, 19, 36, YELLOW);
        screen[0] = late.clone();
        screen[1] = late;
        assert_eq!(
            test_pair(&images(BASE[0]), &screen),
            Err(Error::WrongRetainedPre { x: 16, y: 16 })
        );
    }
}
