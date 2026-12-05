//! CPU integration of raw pre-overlay lanes and already-normalized stock captures.

#[cfg(all(feature = "test-support", target_os = "linux"))]
mod authored_baseline;
#[cfg(all(feature = "test-support", target_os = "linux"))]
mod authored_cohort;
#[cfg(all(feature = "test-support", target_os = "linux"))]
mod authored_metadata;
#[cfg(all(feature = "test-support", target_os = "linux"))]
mod authored_setup;

pub(super) mod asymmetric_map;
mod atlas_copy_provenance;
mod atlas_map;
mod atlas_writes;
mod base_lanes;
use base_lanes as base;
pub(super) mod dispatch_order;
mod display_map;
use display_map as display;
mod geometry;
pub(crate) use geometry::opaque_overlay;

use wgpu::TextureFormat;

const EXTENT: [u32; 2] = [64, 64];

pub struct DisplayBytes<'a> {
    pub format: TextureFormat,
    pub pitch: u32,
    pub raw: &'a [u8],
}

pub struct Route<'a> {
    pub baseline_pre: DisplayBytes<'a>,
    pub measured_pre: DisplayBytes<'a>,
    pub baseline_final_rgba: &'a [u8],
    pub measured_final_rgba: &'a [u8],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Atlas {
        route: usize,
        detail: atlas_map::MapError,
    },
    Pre {
        route: usize,
        measured: bool,
        detail: display::Error,
    },
    Pixels(base::Error),
}

/// Input identities, delivery extent, and completion are checked by the submission witness.
/// Only pre-overlay maps need decoding; stock terminal captures are already RGBA.
/// `stock_rgba` is the authored stock background after the configured display transfer.
pub fn check_routes(routes: &[Route<'_>; 2], stock_rgba: [u8; 4]) -> Result<(), Error> {
    let mut attempts = Vec::with_capacity(2);
    for (route, attempt) in routes.iter().enumerate() {
        let normalize = |bytes: &DisplayBytes<'_>, measured| {
            display::decode(bytes.format, EXTENT, bytes.pitch, bytes.raw).map_err(|detail| {
                Error::Pre {
                    route,
                    measured,
                    detail,
                }
            })
        };
        attempts.push((
            normalize(&attempt.baseline_pre, false)?,
            normalize(&attempt.measured_pre, true)?,
        ));
    }
    let normalized = std::array::from_fn(|i| base::Attempt {
        baseline_pre: &attempts[i].0,
        measured_pre: &attempts[i].1,
        baseline_final: routes[i].baseline_final_rgba,
        measured_final: routes[i].measured_final_rgba,
    });
    base::check_pair(normalized, [stock_rgba, base::YELLOW]).map_err(Error::Pixels)
}

/// Run after the physical copy/map join. Identical payloads cannot verify lane identity.
pub fn check_measured(
    routes: &[Route<'_>; 2],
    atlases: [&[u8]; 2],
    stock_rgba: [u8; 4],
) -> Result<(), Error> {
    for (route, raw) in atlases.into_iter().enumerate() {
        atlas_map::check_opaque_atlas(raw).map_err(|detail| Error::Atlas { route, detail })?;
    }
    check_routes(routes, stock_rgba)
}

mod terminal_matrix;

#[cfg(test)]
mod tests {
    use super::*;
    const N: usize = 64;
    const PITCH: u32 = 256;
    const SENTINELS: [[u8; 4]; 2] = [[7, 31, 66, 255], [255, 255, 0, 255]];
    const YELLOW: [u8; 4] = [255, 255, 0, 255];
    const RED: [u8; 4] = [255, 0, 0, 255];

    fn paint(image: &mut [u8], [left, top, right, bottom]: [usize; 4], pixel: [u8; 4]) {
        for y in top..bottom {
            for x in left..right {
                let i = 4 * (y * N + x);
                image[i..i + 4].copy_from_slice(&pixel);
            }
        }
    }

    fn fixture(sentinel: [u8; 4], format: TextureFormat) -> [Vec<u8>; 4] {
        let pre = sentinel.repeat(N * N);
        let mut final_base = pre.clone();
        paint(&mut final_base, [16, 16, 48, 48], RED);
        paint(&mut final_base, [26, 30, 34, 38], YELLOW);
        let mut final_measured = final_base.clone();
        paint(&mut final_measured, [20, 36, 28, 44], YELLOW);
        let mut raw = pre;
        if format == TextureFormat::Bgra8UnormSrgb {
            for pixel in raw.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }
        [raw.clone(), raw, final_base, final_measured]
    }

    fn route(image: &[Vec<u8>; 4], format: TextureFormat) -> Route<'_> {
        let lane = |index: usize| DisplayBytes {
            format,
            pitch: PITCH,
            raw: &image[index],
        };
        Route {
            baseline_pre: lane(0),
            measured_pre: lane(1),
            baseline_final_rgba: &image[2],
            measured_final_rgba: &image[3],
        }
    }

    #[test]
    fn mixed_raw_orders_use_stock_rgba_without_a_second_swizzle() {
        let rgba = TextureFormat::Rgba8UnormSrgb;
        let bgra = TextureFormat::Bgra8UnormSrgb;
        let stock = fixture(SENTINELS[0], rgba);
        let screen = fixture(SENTINELS[1], bgra);
        assert_eq!(
            check_routes(&[route(&stock, rgba), route(&screen, bgra)], SENTINELS[0]),
            Ok(())
        );
    }

    #[test]
    fn witnessed_stock_sentinel_can_differ_from_the_cpu_fixture_color() {
        let bgra = TextureFormat::Bgra8UnormSrgb;
        let rgba = TextureFormat::Rgba8UnormSrgb;
        let stock = fixture([17, 92, 133, 255], bgra);
        let screen = fixture(YELLOW, rgba);
        assert_eq!(
            check_routes(
                &[route(&stock, bgra), route(&screen, rgba)],
                [17, 92, 133, 255]
            ),
            Ok(())
        );
    }

    #[test]
    fn coherent_wrong_stock_rgb_fails_for_both_raw_orders() {
        for format in [TextureFormat::Rgba8UnormSrgb, TextureFormat::Bgra8UnormSrgb] {
            let stock = fixture([66, 31, 7, 255], format);
            let screen = fixture(YELLOW, format);
            assert_eq!(
                check_routes(
                    &[route(&stock, format), route(&screen, format)],
                    SENTINELS[0]
                ),
                Err(Error::Pixels(base::Error::WrongBase { route: 0, lane: 0 }))
            );
        }
    }

    #[test]
    fn coherent_wrong_stock_alpha_fails_with_valid_atlases() {
        let format = TextureFormat::Bgra8UnormSrgb;
        let stock = fixture([7, 31, 66, 254], format);
        let screen = fixture(YELLOW, format);
        let mut atlas = vec![0x88; 2048];
        for row in atlas.chunks_exact_mut(256) {
            row[..32].copy_from_slice(&YELLOW.repeat(8));
        }
        assert_eq!(
            check_measured(
                &[route(&stock, format), route(&screen, format)],
                [&atlas, &atlas],
                SENTINELS[0]
            ),
            Err(Error::Pixels(base::Error::WrongBase { route: 0, lane: 0 }))
        );
    }

    #[test]
    fn stock_baseline_with_the_retained_sentinel_is_ambiguous() {
        let rgba = TextureFormat::Rgba8UnormSrgb;
        let stock = fixture(YELLOW, rgba);
        let screen = fixture(YELLOW, rgba);
        assert_eq!(
            check_routes(&[route(&stock, rgba), route(&screen, rgba)], YELLOW),
            Err(Error::Pixels(base::Error::AmbiguousSentinels))
        );
    }

    #[test]
    fn malformed_measured_pre_fails_before_the_exact_mask_oracle() {
        let rgba = TextureFormat::Rgba8UnormSrgb;
        let stock = fixture(SENTINELS[0], rgba);
        let screen = fixture(SENTINELS[1], rgba);
        let mut stock = route(&stock, rgba);
        stock.measured_pre.pitch = 512;
        assert_eq!(
            check_routes(&[stock, route(&screen, rgba)], SENTINELS[0]),
            Err(Error::Pre {
                route: 0,
                measured: true,
                detail: display::Error::Footprint
            })
        );
    }

    #[test]
    fn swapping_raw_lanes_between_routes_fails_even_with_the_right_final_mask() {
        let rgba = TextureFormat::Rgba8UnormSrgb;
        let stock = fixture(SENTINELS[0], rgba);
        let screen = fixture(SENTINELS[1], rgba);
        let mut stock = route(&stock, rgba);
        stock.measured_pre.raw = &screen[1];
        assert_eq!(
            check_routes(&[stock, route(&screen, rgba)], SENTINELS[0]),
            Err(Error::Pixels(base::Error::WrongBase { route: 0, lane: 1 }))
        );
    }
    #[test]
    fn both_routes_require_their_own_valid_raw_atlas_payload() {
        let rgba = TextureFormat::Rgba8UnormSrgb;
        let stock = fixture(SENTINELS[0], rgba);
        let screen = fixture(SENTINELS[1], rgba);
        let routes = || [route(&stock, rgba), route(&screen, rgba)];
        let mut atlas = vec![0xdd; 2048];
        for row in atlas.chunks_exact_mut(256) {
            row[..32].copy_from_slice(&YELLOW.repeat(8));
        }
        assert_eq!(
            check_measured(&routes(), [&atlas, &atlas], SENTINELS[0]),
            Ok(())
        );
        assert_eq!(
            check_measured(&routes(), [&atlas[..1824], &atlas], SENTINELS[0]),
            Err(Error::Atlas {
                route: 0,
                detail: atlas_map::MapError::Length(1824),
            })
        );
        let blank = vec![0; 2048];
        assert_eq!(
            check_measured(&routes(), [&atlas, &blank], SENTINELS[0]),
            Err(Error::Atlas {
                route: 1,
                detail: atlas_map::MapError::Pixel {
                    x: 0,
                    y: 0,
                    actual: [0; 4]
                },
            })
        );
    }

    #[test]
    fn valid_atlases_do_not_excuse_missing_composite() {
        let rgba = TextureFormat::Rgba8UnormSrgb;
        let stock = fixture(SENTINELS[0], rgba);
        let screen = fixture(SENTINELS[1], rgba);
        let mut broken = route(&stock, rgba);
        broken.measured_final_rgba = broken.baseline_final_rgba;
        let mut atlas = vec![0; 2048];
        for row in atlas.chunks_exact_mut(256) {
            row[..32].copy_from_slice(&YELLOW.repeat(8));
        }
        assert!(matches!(
            check_measured(
                &[broken, route(&screen, rgba)],
                [&atlas, &atlas],
                SENTINELS[0]
            ),
            Err(Error::Pixels(_)),
        ));
    }
}
