use super::base::authored::Lane as AuthoredLane;
use super::display::{self, DeliveryError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RouteMode {
    StockBaseline,
    StockMeasured,
    RetainedBaseline,
    RetainedMeasured,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CaptureError {
    Pre(display::Error),
    Terminal(DeliveryError),
    Pixels(AuthoredLane, super::base::authored::Error),
    AtlasMissing,
    AtlasUnexpected,
    Atlas(super::atlas_map::MapError),
}

fn selected_lanes(mode: RouteMode) -> (AuthoredLane, AuthoredLane, bool) {
    match mode {
        RouteMode::StockBaseline => (
            AuthoredLane::StockBaselinePre,
            AuthoredLane::StockBaselineFinal,
            false,
        ),
        RouteMode::StockMeasured => (
            AuthoredLane::StockMeasuredPre,
            AuthoredLane::StockMeasuredFinal,
            true,
        ),
        RouteMode::RetainedBaseline => (
            AuthoredLane::RetainedBaselinePre,
            AuthoredLane::RetainedBaselineFinal,
            false,
        ),
        RouteMode::RetainedMeasured => (
            AuthoredLane::RetainedMeasuredPre,
            AuthoredLane::RetainedMeasuredFinal,
            true,
        ),
    }
}

pub(super) fn check_capture(
    capture: &CaptureBytes<'_>,
    mode: RouteMode,
    atlas: Option<&[u8]>,
) -> Result<(), CaptureError> {
    let (pre_lane, terminal_lane, measured) = selected_lanes(mode);
    let pre = display::decode(
        capture.pre.format,
        EXTENT,
        capture.pre.pitch,
        capture.pre.raw,
    )
    .map_err(CaptureError::Pre)?;
    capture
        .check_terminal(EXTENT)
        .map_err(CaptureError::Terminal)?;
    super::base::authored::check_lane(&pre, pre_lane)
        .map_err(|error| CaptureError::Pixels(pre_lane, error))?;
    super::base::authored::check_lane(&capture.delivered.pixels, terminal_lane)
        .map_err(|error| CaptureError::Pixels(terminal_lane, error))?;
    match (measured, atlas) {
        (false, Some(_)) => Err(CaptureError::AtlasUnexpected),
        (true, None) => Err(CaptureError::AtlasMissing),
        (true, Some(raw)) => super::atlas_map::check_opaque_atlas(raw).map_err(CaptureError::Atlas),
        (false, None) => Ok(()),
    }
}

use worldrunner_render_scene::offscreen::RgbaImage;

use super::{DisplayBytes, EXTENT, Route, check_measured};

pub(super) struct CaptureBytes<'a> {
    pub pre: DisplayBytes<'a>,
    pub terminal: DisplayBytes<'a>,
    pub delivered: &'a RgbaImage,
}

pub(super) struct Pair<'a> {
    pub baseline: CaptureBytes<'a>,
    pub measured: CaptureBytes<'a>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error {
    Terminal {
        route: usize,
        measured: bool,
        detail: display::DeliveryError,
    },
    Composite(super::Error),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AsymmetricError {
    Pre(display::Error),
    Terminal(display::DeliveryError),
    Projection(super::asymmetric_map::Error),
}

/// Check the asymmetric byte lanes after the original copy/map/dispatch identity joins.
pub(super) fn check_asymmetric_capture(
    capture: &CaptureBytes<'_>,
    atlas: &[u8],
    projection: super::asymmetric_map::Projection,
) -> Result<(), AsymmetricError> {
    const EXTENT: [u32; 2] = [16, 16];
    let pre = &capture.pre;
    let normalized =
        display::decode(pre.format, EXTENT, pre.pitch, pre.raw).map_err(AsymmetricError::Pre)?;
    capture
        .check_terminal(EXTENT)
        .map_err(AsymmetricError::Terminal)?;
    super::asymmetric_map::check_full_projection(
        atlas,
        &normalized,
        &capture.delivered.pixels,
        projection,
    )
    .map_err(AsymmetricError::Projection)
}

impl CaptureBytes<'_> {
    fn check_terminal(&self, extent: [u32; 2]) -> Result<(), display::DeliveryError> {
        let terminal = &self.terminal;
        display::check_delivery(
            terminal.format,
            extent,
            terminal.pitch,
            terminal.raw,
            self.delivered,
        )
    }
}

/// Pairs are ordered stock then retained. Physical identity must already be established.
pub(super) fn check(
    pairs: [Pair<'_>; 2],
    atlases: [&[u8]; 2],
    stock_rgba: [u8; 4],
) -> Result<(), Error> {
    let [stock, retained] = pairs;
    check_measured(&[stock.check(0)?, retained.check(1)?], atlases, stock_rgba)
        .map_err(Error::Composite)
}

impl<'a> Pair<'a> {
    fn check(self, route: usize) -> Result<Route<'a>, Error> {
        let [baseline, measured] = [self.baseline, self.measured];
        for (index, capture) in [&baseline, &measured].into_iter().enumerate() {
            capture
                .check_terminal(EXTENT)
                .map_err(|detail| Error::Terminal {
                    route,
                    measured: index == 1,
                    detail,
                })?;
        }
        Ok(Route {
            baseline_pre: baseline.pre,
            measured_pre: measured.pre,
            baseline_final_rgba: &baseline.delivered.pixels,
            measured_final_rgba: &measured.delivered.pixels,
        })
    }
}

#[cfg(test)]
mod tests {
    use wgpu::TextureFormat::{self, Bgra8UnormSrgb, Rgba8UnormSrgb};
    use worldrunner_render_scene::Viewport;

    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const YELLOW: [u8; 4] = [255, 255, 0, 255];
    const STOCK: [u8; 4] = [17, 92, 133, 255];
    const PITCH: u32 = 256;
    const RAW_LENGTH: usize = 16384;

    struct Lane {
        format: TextureFormat,
        pre: Vec<u8>,
        terminal: Vec<u8>,
        delivered: RgbaImage,
    }

    impl Lane {
        fn capture(&self) -> CaptureBytes<'_> {
            let lane = |raw| DisplayBytes {
                format: self.format,
                pitch: PITCH,
                raw,
            };
            CaptureBytes {
                pre: lane(&self.pre),
                terminal: lane(&self.terminal),
                delivered: &self.delivered,
            }
        }
    }

    fn fixture() -> [[Lane; 2]; 2] {
        [STOCK, YELLOW].map(|base| {
            let format = fixture_format(base);
            [false, true].map(|measured| fixture_lane(base, format, measured))
        })
    }

    fn fixture_format(base: [u8; 4]) -> TextureFormat {
        if base == YELLOW {
            Rgba8UnormSrgb
        } else {
            Bgra8UnormSrgb
        }
    }

    fn fixture_lane(base: [u8; 4], format: TextureFormat, measured: bool) -> Lane {
        let pixels = fixture_pixels(base, measured);
        Lane {
            format,
            pre: fixture_raw(format, base.repeat(64 * 64)),
            terminal: fixture_raw(format, pixels.clone()),
            delivered: RgbaImage {
                viewport: Viewport {
                    width: 64,
                    height: 64,
                },
                pixels,
            },
        }
    }

    fn fixture_pixels(base: [u8; 4], measured: bool) -> Vec<u8> {
        (0..64)
            .flat_map(|y| {
                (0..64).flat_map(move |x| {
                    if (26..34).contains(&x) && (30..38).contains(&y)
                        || measured && (20..28).contains(&x) && (36..44).contains(&y)
                    {
                        YELLOW
                    } else if (16..48).contains(&x) && (16..48).contains(&y) {
                        RED
                    } else {
                        base
                    }
                })
            })
            .collect()
    }

    fn fixture_raw(format: TextureFormat, mut rgba: Vec<u8>) -> Vec<u8> {
        if format == Bgra8UnormSrgb {
            for pixel in rgba.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }
        rgba
    }

    fn verify(lanes: &[[Lane; 2]; 2]) -> Result<(), Error> {
        let mut atlas = vec![0xA5; 2048];
        for row in atlas.chunks_exact_mut(256) {
            row[..32].copy_from_slice(&YELLOW.repeat(8));
        }
        check(
            lanes.each_ref().map(|[baseline, measured]| Pair {
                baseline: baseline.capture(),
                measured: measured.capture(),
            }),
            [&atlas, &atlas],
            STOCK,
        )
    }

    #[test]
    fn all_four_terminal_maps_match_the_correct_deliveries() {
        assert_eq!(verify(&fixture()), Ok(()));
    }

    #[test]
    fn matching_maps_and_delivery_cannot_supply_the_stock_sentinel() {
        let mut lanes = fixture();
        for lane in &mut lanes[0] {
            for pixel in lane.pre.chunks_exact_mut(4) {
                pixel[3] = 254;
            }
            for (raw, delivered) in lane
                .terminal
                .chunks_exact_mut(4)
                .zip(lane.delivered.pixels.chunks_exact_mut(4))
            {
                if delivered == STOCK {
                    raw[3] = 254;
                    delivered[3] = 254;
                }
            }
        }
        assert_eq!(
            verify(&lanes),
            Err(Error::Composite(super::super::Error::Pixels(
                super::super::base::Error::WrongBase { route: 0, lane: 0 }
            )))
        );
    }

    fn refuses_every_slot(mutate: impl Fn(&mut Lane), detail: &display::DeliveryError) {
        let results = [0, 1].map(|route| {
            [0, 1].map(|index| {
                let mut lanes = fixture();
                mutate(&mut lanes[route][index]);
                verify(&lanes)
            })
        });
        assert!(
            results.iter().enumerate().all(|(route, pair)| {
                pair.iter().enumerate().all(|(index, actual)| {
                    matches!(actual, Err(Error::Terminal {
                route: rejected, measured, detail: actual,
            }) if *rejected == route && *measured == (index == 1) && *actual == *detail)
                })
            }),
            "{results:?}"
        );
    }

    #[test]
    fn an_alpha_mismatch_at_the_last_pixel_fails_at_every_slot() {
        refuses_every_slot(
            |lane| *lane.terminal.last_mut().unwrap() ^= 1,
            &display::DeliveryError::Pixel { x: 63, y: 63 },
        );
    }

    #[test]
    fn a_matching_payload_with_an_extra_tail_fails_at_every_slot() {
        refuses_every_slot(
            |lane| lane.terminal.push(0),
            &display::DeliveryError::Raw(display::Error::Length {
                expected: RAW_LENGTH,
                actual: RAW_LENGTH + 1,
            }),
        );
    }

    #[test]
    fn a_same_area_wrong_viewport_fails_at_every_slot() {
        refuses_every_slot(
            |lane| {
                lane.delivered.viewport = Viewport {
                    width: 32,
                    height: 128,
                }
            },
            &display::DeliveryError::Viewport,
        );
    }

    #[test]
    fn four_selected_modes_check_pre_and_delivered_pixels_with_their_authored_lane() {
        let mut lanes = fixture();
        author_stock_fixture(&mut lanes);
        let atlas = opaque_atlas();
        for (mode, route, measured) in [
            (RouteMode::StockBaseline, 0, false),
            (RouteMode::StockMeasured, 0, true),
            (RouteMode::RetainedBaseline, 1, false),
            (RouteMode::RetainedMeasured, 1, true),
        ] {
            assert_eq!(
                check_capture(
                    &lanes[route][usize::from(measured)].capture(),
                    mode,
                    measured.then_some(atlas.as_slice()),
                ),
                Ok(()),
                "{mode:?}"
            );
        }
    }

    fn author_stock_fixture(lanes: &mut [[Lane; 2]; 2]) {
        for lane in &mut lanes[0] {
            let raw_base = [133, 92, 17, 255];
            let raw_authored = [255, 0, 0, 255];
            for raw in [&mut lane.pre, &mut lane.terminal] {
                for pixel in raw.chunks_exact_mut(4) {
                    if pixel == raw_base {
                        pixel.copy_from_slice(&raw_authored);
                    }
                }
            }
            for pixel in lane.delivered.pixels.chunks_exact_mut(4) {
                if pixel == STOCK {
                    pixel.copy_from_slice(&[0, 0, 255, 255]);
                }
            }
        }
    }

    fn opaque_atlas() -> Vec<u8> {
        let mut atlas = vec![0xA5; 2048];
        for row in atlas.chunks_exact_mut(256) {
            row[..32].copy_from_slice(&YELLOW.repeat(8));
        }
        atlas
    }

    #[test]
    fn measured_requires_an_exact_opaque_atlas_and_baseline_forbids_one() {
        let mut lanes = fixture();
        author_stock_fixture(&mut lanes);
        let atlas = opaque_atlas();
        for (mode, route, measured) in [
            (RouteMode::StockBaseline, 0, false),
            (RouteMode::StockMeasured, 0, true),
            (RouteMode::RetainedBaseline, 1, false),
            (RouteMode::RetainedMeasured, 1, true),
        ] {
            let result = check_capture(
                &lanes[route][usize::from(measured)].capture(),
                mode,
                if measured { None } else { Some(&atlas) },
            );
            assert_eq!(
                result,
                if measured {
                    Err(CaptureError::AtlasMissing)
                } else {
                    Err(CaptureError::AtlasUnexpected)
                },
                "{mode:?}"
            );
        }
        let mut non_opaque = opaque_atlas();
        non_opaque[0] = 0;
        assert_eq!(
            check_capture(
                &lanes[0][1].capture(),
                RouteMode::StockMeasured,
                Some(&non_opaque)
            ),
            Err(CaptureError::Atlas(
                super::super::atlas_map::MapError::Pixel {
                    x: 0,
                    y: 0,
                    actual: [0, 255, 0, 255],
                }
            ))
        );
    }

    #[test]
    fn independent_pre_and_delivered_pixel_oracles_reject_outside_damage() {
        let mut lanes = fixture();
        author_stock_fixture(&mut lanes);
        lanes[0][0].pre[RAW_LENGTH - 4] ^= 1;
        assert!(matches!(
            check_capture(&lanes[0][0].capture(), RouteMode::StockBaseline, None),
            Err(CaptureError::Pixels(
                AuthoredLane::StockBaselinePre,
                super::super::base::authored::Error::Pixel { x: 63, y: 63, .. }
            ))
        ));
        lanes[0][0].pre[RAW_LENGTH - 4] ^= 1;
        lanes[0][0].delivered.pixels[RAW_LENGTH - 2] ^= 1;
        lanes[0][0].terminal[RAW_LENGTH - 4] ^= 1;
        assert!(matches!(
            check_capture(&lanes[0][0].capture(), RouteMode::StockBaseline, None),
            Err(CaptureError::Pixels(
                AuthoredLane::StockBaselineFinal,
                super::super::base::authored::Error::Pixel { x: 63, y: 63, .. }
            ))
        ));
    }

    #[test]
    fn terminal_delivery_is_checked_before_the_delivered_pixel_oracle() {
        let mut lanes = fixture();
        lanes[1][0].terminal[RAW_LENGTH - 4] ^= 1;
        assert_eq!(
            check_capture(&lanes[1][0].capture(), RouteMode::RetainedBaseline, None),
            Err(CaptureError::Terminal(display::DeliveryError::Pixel {
                x: 63,
                y: 63,
            }))
        );
    }

    #[test]
    fn malformed_pre_bytes_are_rejected_by_the_original_decoder() {
        let lanes = fixture();
        let mut capture = lanes[1][0].capture();
        capture.pre.pitch = 512;
        assert_eq!(
            check_capture(&capture, RouteMode::RetainedBaseline, None),
            Err(CaptureError::Pre(display::Error::Footprint))
        );
    }
}

#[cfg(test)]
mod asymmetric_tests {
    use wgpu::TextureFormat::Bgra8UnormSrgb;
    use worldrunner_render_scene::Viewport;

    use super::super::asymmetric_map::{Error as ProjectionError, Projection};
    use super::*;

    const BASE: [u8; 4] = [29, 51, 77, 255];
    const A: [[u8; 4]; 4] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 0, 255],
    ];
    const B: [[u8; 4]; 4] = [
        [0, 255, 255, 255],
        [255, 0, 255, 255],
        [255, 255, 255, 255],
        [128, 64, 32, 255],
    ];

    struct Fixture {
        pre: Vec<u8>,
        terminal: Vec<u8>,
        delivered: RgbaImage,
        atlas: Vec<u8>,
    }

    fn padded_bgra(rgba: &[u8]) -> Vec<u8> {
        let mut raw = vec![0x32; 4096];
        for (row, output) in rgba.chunks_exact(64).zip(raw.chunks_exact_mut(256)) {
            for (pixel, output) in row.chunks_exact(4).zip(output[..64].chunks_exact_mut(4)) {
                output.copy_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        raw
    }

    impl Fixture {
        fn new() -> Self {
            let mut atlas = vec![0x98; 2048];
            for row in atlas.chunks_exact_mut(256) {
                row[..32].copy_from_slice(&[13, 37, 73, 255].repeat(8));
            }
            for ([x, y], patch) in [([1, 5], A), ([5, 2], B)] {
                for (i, pixel) in patch.into_iter().enumerate() {
                    let offset = 256 * (y + i / 2) + 4 * (x + i % 2);
                    atlas[offset..offset + 4].copy_from_slice(&pixel);
                }
            }
            let base = BASE.repeat(256);
            let mut pixels = base.clone();
            for (xy, pixel) in [[4, 9], [5, 9], [4, 10], [5, 10]]
                .into_iter()
                .zip([B[2], B[3], B[0], B[1]])
            {
                let offset = 4 * (xy[1] * 16 + xy[0]);
                pixels[offset..offset + 4].copy_from_slice(&pixel);
            }
            Self {
                pre: padded_bgra(&base),
                terminal: padded_bgra(&pixels),
                delivered: RgbaImage {
                    viewport: Viewport {
                        width: 16,
                        height: 16,
                    },
                    pixels,
                },
                atlas,
            }
        }

        fn check(&self) -> Result<(), AsymmetricError> {
            let lane = |raw| DisplayBytes {
                format: Bgra8UnormSrgb,
                pitch: 256,
                raw,
            };
            check_asymmetric_capture(
                &CaptureBytes {
                    pre: lane(&self.pre),
                    terminal: lane(&self.terminal),
                    delivered: &self.delivered,
                },
                &self.atlas,
                Projection::ExactB,
            )
        }
    }

    #[test]
    fn asymmetric_capture_normalizes_padded_bgra_without_reswizzling_delivery() {
        assert_eq!(Fixture::new().check(), Ok(()));
    }

    #[test]
    fn asymmetric_capture_refuses_pre_missing_final_padding() {
        let mut fixture = Fixture::new();
        fixture.pre.truncate(3904);
        assert_eq!(
            fixture.check(),
            Err(AsymmetricError::Pre(display::Error::Length {
                expected: 4096,
                actual: 3904
            }))
        );
    }

    #[test]
    fn asymmetric_capture_refuses_terminal_tail_and_same_area_wrong_delivery_extent() {
        let mut fixture = Fixture::new();
        fixture.terminal.push(0);
        assert_eq!(
            fixture.check(),
            Err(AsymmetricError::Terminal(display::DeliveryError::Raw(
                display::Error::Length {
                    expected: 4096,
                    actual: 4097
                }
            )))
        );
        fixture.terminal.pop();
        fixture.delivered.viewport = Viewport {
            width: 8,
            height: 32,
        };
        assert_eq!(
            fixture.check(),
            Err(AsymmetricError::Terminal(display::DeliveryError::Viewport))
        );
    }

    #[test]
    fn asymmetric_capture_separates_bad_terminal_from_matching_bad_delivery() {
        let mut fixture = Fixture::new();
        fixture.terminal[15 * 256 + 63] = 254;
        assert_eq!(
            fixture.check(),
            Err(AsymmetricError::Terminal(display::DeliveryError::Pixel {
                x: 15,
                y: 15
            }))
        );
        fixture.delivered.pixels[1023] = 254;
        assert_eq!(
            fixture.check(),
            Err(AsymmetricError::Projection(ProjectionError::DisplayTexel(
                [15, 15]
            )))
        );
    }
}
