#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    WrongSceneView,
    WrongViewExtent,
    WrongOutputExtent,
    ScaledInternalExtent,
    WrongFormat,
    WrongBacking,
    SurfaceFrame,
}

#[derive(Clone, Copy)]
pub(super) struct Geometry<'a> {
    pub scene_view: &'a worldrunner_render_scene::SceneView,
    pub expected_scene_view: &'a worldrunner_render_scene::SceneView,
    pub view_extent: [u32; 2],
    pub expected_view_extent: [u32; 2],
    pub output_extent: [u32; 2],
    pub expected_output_extent: [u32; 2],
    pub internal_extent: [u32; 2],
    pub actual_format: wgpu::TextureFormat,
    pub expected_format: wgpu::TextureFormat,
    pub exact_offscreen_backing: bool,
    pub original_view_backing: bool,
    pub no_surface_frame: bool,
}

pub(super) fn validate(geometry: Geometry<'_>) -> Result<(), Refusal> {
    if geometry.scene_view != geometry.expected_scene_view {
        return Err(Refusal::WrongSceneView);
    }
    if geometry.view_extent != geometry.expected_view_extent {
        return Err(Refusal::WrongViewExtent);
    }
    if geometry.output_extent != geometry.expected_output_extent {
        return Err(Refusal::WrongOutputExtent);
    }
    if geometry.internal_extent != geometry.output_extent {
        return Err(Refusal::ScaledInternalExtent);
    }
    if geometry.actual_format != geometry.expected_format
        || geometry.expected_format != crate::presentation::COLOR
    {
        return Err(Refusal::WrongFormat);
    }
    if !geometry.exact_offscreen_backing || !geometry.original_view_backing {
        return Err(Refusal::WrongBacking);
    }
    if !geometry.no_surface_frame {
        return Err(Refusal::SurfaceFrame);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use worldrunner_render_scene::{CameraPose, OrthographicLens, SceneView, Viewport};

    use super::{Geometry, Refusal, validate};

    const OUTPUT: [u32; 2] = [64, 64];

    fn scene_view(eye_height: i64, far_meters: f32) -> SceneView {
        SceneView::orthographic(
            CameraPose {
                eye_millimeters: [0, -1_000, eye_height],
                target_millimeters: [0, 0, 0],
            },
            OrthographicLens {
                vertical_half_extent_meters: 2.0,
                near_meters: 0.0,
                far_meters,
            },
            [0.0, 0.0, 1.0],
            Viewport {
                width: OUTPUT[0],
                height: OUTPUT[1],
            },
        )
        .unwrap()
    }

    fn valid<'a>(scene_view: &'a SceneView, expected_scene_view: &'a SceneView) -> Geometry<'a> {
        Geometry {
            scene_view,
            expected_scene_view,
            view_extent: OUTPUT,
            expected_view_extent: OUTPUT,
            output_extent: OUTPUT,
            expected_output_extent: OUTPUT,
            internal_extent: OUTPUT,
            actual_format: wgpu::TextureFormat::Rgba8UnormSrgb,
            expected_format: wgpu::TextureFormat::Rgba8UnormSrgb,
            exact_offscreen_backing: true,
            original_view_backing: true,
            no_surface_frame: true,
        }
    }

    #[test]
    fn authored_output_geometry_accepts_exact_64_square_frame() {
        let expected = scene_view(1_000, 1_000.0);
        assert_eq!(validate(valid(&expected, &expected)), Ok(()));
    }

    #[test]
    fn authored_output_rejects_equal_size_view_with_different_camera_pose() {
        let expected = scene_view(1_000, 1_000.0);
        let actual = scene_view(2_000, 1_000.0);
        assert_eq!(
            validate(valid(&actual, &expected)),
            Err(Refusal::WrongSceneView)
        );
    }

    #[test]
    fn authored_output_rejects_equal_size_view_with_different_frame_parameters() {
        let expected = scene_view(1_000, 1_000.0);
        let actual = scene_view(1_000, 2_000.0);
        assert_eq!(
            validate(valid(&actual, &expected)),
            Err(Refusal::WrongSceneView)
        );
    }

    #[test]
    fn authored_output_geometry_rejects_scaled_internal_extent() {
        let expected = scene_view(1_000, 1_000.0);
        assert_eq!(
            validate(Geometry {
                internal_extent: [32, 32],
                ..valid(&expected, &expected)
            }),
            Err(Refusal::ScaledInternalExtent)
        );
    }

    #[test]
    fn output_geometry_checks_each_independent_route_fact() {
        let expected = scene_view(1_000, 1_000.0);
        let cases = [
            (
                Geometry {
                    view_extent: [32, 64],
                    ..valid(&expected, &expected)
                },
                Refusal::WrongViewExtent,
            ),
            (
                Geometry {
                    output_extent: [32, 64],
                    ..valid(&expected, &expected)
                },
                Refusal::WrongOutputExtent,
            ),
            (
                Geometry {
                    actual_format: wgpu::TextureFormat::Rgba8Unorm,
                    ..valid(&expected, &expected)
                },
                Refusal::WrongFormat,
            ),
            (
                Geometry {
                    expected_format: wgpu::TextureFormat::Rgba8Unorm,
                    ..valid(&expected, &expected)
                },
                Refusal::WrongFormat,
            ),
            (
                Geometry {
                    exact_offscreen_backing: false,
                    ..valid(&expected, &expected)
                },
                Refusal::WrongBacking,
            ),
            (
                Geometry {
                    original_view_backing: false,
                    ..valid(&expected, &expected)
                },
                Refusal::WrongBacking,
            ),
            (
                Geometry {
                    no_surface_frame: false,
                    ..valid(&expected, &expected)
                },
                Refusal::SurfaceFrame,
            ),
        ];
        for (geometry, refusal) in cases {
            assert_eq!(validate(geometry), Err(refusal));
        }
    }
}
