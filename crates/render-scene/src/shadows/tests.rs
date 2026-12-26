mod bias;
mod cascades;
mod census_capture;
mod census_capture_errors;
mod census_tests;
mod compaction;
mod culling;
mod declared_casters;
mod declared_cull;
mod declared_inputs;
mod declared_skinned;
mod declared_terrain_routes;
mod declared_water;
mod deferred_blend;
mod deferred_depth_pixels;
mod deferred_depth_reuse;
mod deferred_frame_depth;
mod deferred_gbuffer;
mod deferred_lighting;
mod deferred_lighting_inputs;
mod deferred_lighting_shadows;
mod deferred_lighting_vertex;
mod deferred_msaa;
mod deferred_plain;
mod deferred_prefix_writer;
mod deferred_refusals;
mod deferred_route_depth;
mod depth_reuse;
mod fade;
mod fixture;
mod forward_split;
mod game_shadows;
mod game_terrain;
mod game_terrain_extent;
mod game_terrain_shadows;
mod geometry;
mod hdr;
mod independent;
mod jitter;
mod lighting_terms;
mod object_records;
mod receiver;
mod retained;
mod sampling;
mod scheduler;
mod sdsm;
mod selection;
mod slice;
mod ssao;
mod streaming;
mod subresources;
mod terms;
mod terrain;
mod toggle;
mod upload_staging;
mod validation;
mod water_identity;
mod water_pcf5;
mod water_response;

use crate::draw::PreparedScene;
use crate::offscreen::OffscreenTarget;
use crate::shadows::ShadowedTarget;
use glam::{Vec3, Vec4};
use worldrunner_render_plan::*;
use worldrunner_render_post::{AttachmentView, PassEntry, PassSlot, ResourceRef};

use super::*;
use crate::lit_model_tests;
use crate::offscreen::capture_scene;
use fixture::{scene, settings, view};

fn context() -> GpuContext {
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty())
        .expect("shadow GPU acceptance requires a real adapter/device; never skip");
    println!("shadow GPU: {:?}", context.adapter().get_info());
    context
}

/// A shadowed scene drawing single-sample into the offscreen target's colour format.
fn shadowed(
    context: &GpuContext,
    scene: &RenderScene,
    settings: DirectionalShadowSettings,
) -> Result<ShadowedScene, ShadowError> {
    ShadowedScene::new(
        context,
        PreparedScene::new(scene)?,
        settings,
        ShadowedTarget::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
}

#[test]
fn settings_reject_invalid_fits_and_biases() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let limits = wgpu::Limits::default();
    settings().validate(&limits).unwrap();
    for invalid in [
        DirectionalShadowSettings {
            focus_meters: Vec3::NAN,
            ..settings()
        },
        DirectionalShadowSettings {
            half_extent_meters: 0.0,
            ..settings()
        },
        DirectionalShadowSettings {
            half_extent_meters: f32::INFINITY,
            ..settings()
        },
        DirectionalShadowSettings {
            depth_half_extent_meters: -1.0,
            ..settings()
        },
        DirectionalShadowSettings {
            depth_half_extent_meters: f32::MAX,
            ..settings()
        },
        DirectionalShadowSettings {
            depth_bias: -0.001,
            ..settings()
        },
        DirectionalShadowSettings {
            depth_bias: 1.0,
            ..settings()
        },
        DirectionalShadowSettings {
            normal_bias_meters: f32::NAN,
            ..settings()
        },
        DirectionalShadowSettings {
            normal_bias_meters: -1.0,
            ..settings()
        },
    ] {
        assert!(
            matches!(invalid.validate(&limits), Err(ShadowError::InvalidSettings)),
            "{invalid:?}"
        );
    }
}

#[test]
fn settings_reject_unbounded_allocations_and_honor_device_limits() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let limits = wgpu::Limits::default();
    for resolution in [0, MAX_SHADOW_RESOLUTION + 1, u32::MAX] {
        assert!(matches!(
            DirectionalShadowSettings {
                resolution,
                ..settings()
            }
            .validate(&limits),
            Err(ShadowError::Resolution { .. })
        ));
    }
    let small = wgpu::Limits {
        max_texture_dimension_2d: 128,
        ..limits
    };
    assert!(matches!(
        settings().validate(&small),
        Err(ShadowError::Resolution { limit: 128, .. })
    ));
}

#[test]
fn light_projection_maps_focus_and_handles_vertical_sun() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for sun in [Vec3::Z, -Vec3::Z, Vec3::new(0.6, 0.0, 0.8)] {
        let matrix = settings().matrix(sun).unwrap();
        let center = matrix.project_point3(settings().focus_meters);
        assert!(center.abs_diff_eq(Vec3::new(0.0, 0.0, 0.5), 1e-5));
        assert!(matrix.project_point3(settings().focus_meters + sun).z < center.z);
    }
}

fn with_cascades(effects: &SceneEffects, extents: Vec<u64>, blend: u64) -> SceneEffects {
    let mut parts =
        fixture::effects_parts(i64::from(effects.sun().direction.components_micro()[0]));
    parts.shadows = SceneShadowCascades::new(extents, blend).unwrap();
    SceneEffects::new(parts).unwrap()
}

#[test]
fn cascades_and_blending_are_supported_with_a_bounded_count() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let effects = fixture::effects(600_000);
    for supported in [
        with_cascades(&effects, vec![1_000, 4_000], 0),
        with_cascades(&effects, vec![4_000], 1),
    ] {
        settings::validate_effects(&supported).unwrap();
    }
}

#[test]
fn shadowed_shader_is_valid_wgsl() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for source in [
        resources::SHADOWED_WGSL,
        resources::shadowed_terrain_source(),
    ] {
        let module = naga::front::wgsl::parse_str(source).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap();
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "test projects known visible points into a small bounded viewport"
)]
fn at_view(image: &RgbaImage, position: Vec3, view: &SceneView) -> u8 {
    let ndc = view.view_projection_matrix().project_point3(position);
    let x = ((ndc.x * 0.5 + 0.5) * 257.0) as usize;
    let y = ((-ndc.y * 0.5 + 0.5) * 241.0) as usize;
    image.pixels[(y * 257 + x) * 4]
}

fn at(image: &RgbaImage, position: Vec3) -> u8 {
    at_view(image, position, &view())
}

fn assert_shadow(image: &RgbaImage, baseline: &RgbaImage, point: Vec3) {
    let lit = at(baseline, point);
    let dark = at(image, point);
    assert!(
        i16::from(lit) - i16::from(dark) > 40,
        "receiver {point:?}: baseline {lit}, shadow {dark}"
    );
}

fn assert_lit(image: &RgbaImage, baseline: &RgbaImage, point: Vec3) {
    let lit = at(baseline, point);
    let actual = at(image, point);
    assert!(
        lit.abs_diff(actual) <= 2,
        "receiver {point:?}: baseline {lit}, actual {actual}"
    );
}

#[test]
fn gpu_receiver_darkens_only_in_geometric_shadow_and_has_pcf_edges() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let baseline = capture_scene(&context, &source, &view()).unwrap();
    let image = capture_scene_shadowed(&context, &source, &view(), settings()).unwrap();
    assert_shadow(&image, &baseline, Vec3::new(-0.75, 0.0, 0.0));
    assert_lit(&image, &baseline, Vec3::new(1.0, 0.0, 0.0));

    let inverse = view().view_projection_matrix().inverse();
    let eye = view().eye_meters();
    let mut dark_inside = 0;
    let mut lit_outside = 0;
    let mut soft_edge = 0;
    for y in 0_u16..241 {
        for x in 0_u16..257 {
            let clip = Vec4::new(
                (f32::from(x) + 0.5) / 257.0 * 2.0 - 1.0,
                1.0 - (f32::from(y) + 0.5) / 241.0 * 2.0,
                0.5,
                1.0,
            );
            let world = inverse * clip;
            let ray = world.truncate() / world.w - eye;
            let ground = eye + ray * (-eye.z / ray.z);
            if ground.x.abs() > 2.8 || ground.y.abs() > 2.8 {
                continue;
            }
            let on_caster = eye + ray * ((1.0 - eye.z) / ray.z);
            if on_caster.x.abs() < 0.32 && on_caster.y.abs() < 0.32 {
                continue;
            }
            let offset = (usize::from(y) * 257 + usize::from(x)) * 4;
            let diff = i16::from(baseline.pixels[offset]) - i16::from(image.pixels[offset]);
            let distance = (ground.x + 0.75).abs().max(ground.y.abs());
            if distance < 0.23 {
                assert!(
                    diff > 40,
                    "inside geometric shadow at {ground:?}, delta {diff}"
                );
                dark_inside += 1;
            } else if distance > 0.38 {
                assert!(
                    diff.abs() <= 2,
                    "outside geometric shadow at {ground:?}, delta {diff}"
                );
                lit_outside += 1;
            } else if (5..40).contains(&diff) {
                soft_edge += 1;
            }
        }
    }
    println!("geometric receiver pixels: dark={dark_inside}, lit={lit_outside}, PCF={soft_edge}");
    assert!(dark_inside > 50 && lit_outside > 5_000 && soft_edge > 10);
    assert!(
        image == capture_scene_shadowed(&context, &source, &view(), settings()).unwrap(),
        "repeat captures deterministic"
    );
}

#[test]
fn gpu_no_occluder_and_receiver_bias_do_not_create_self_shadow_acne() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[], 600_000, None);
    let baseline = capture_scene(&context, &source, &view()).unwrap();
    for bias in [0.001, 0.003] {
        let image = capture_scene_shadowed(
            &context,
            &source,
            &view(),
            DirectionalShadowSettings {
                depth_bias: bias,
                ..settings()
            },
        )
        .unwrap();
        let max_delta = baseline
            .pixels
            .iter()
            .zip(&image.pixels)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(
            max_delta <= 1,
            "unoccluded sloped-light receiver self acne: delta={max_delta}"
        );
    }
    // A positive bias must not erase contact-area occlusion.
    let caster = scene(&[[0, 0, 100]], 600_000, None);
    let baseline = capture_scene(&context, &caster, &view()).unwrap();
    let image = capture_scene_shadowed(&context, &caster, &view(), settings()).unwrap();
    assert_shadow(&image, &baseline, Vec3::new(-0.34, 0.0, 0.0));
}

#[test]
fn gpu_retained_frame_updates_light_fit_resolution_and_moves_object_shadow() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let first = target.read_rgba8(&context).unwrap();
    renderer.set_effects(&fixture::effects(-600_000)).unwrap();
    renderer
        .set_settings(
            &context,
            DirectionalShadowSettings {
                resolution: 1024,
                ..settings()
            },
        )
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let second = target.read_rgba8(&context).unwrap();
    let reversed = scene(&[[0, 0, 1_000]], -600_000, None);
    let baseline = capture_scene(&context, &reversed, &view()).unwrap();
    assert_shadow(&second, &baseline, Vec3::new(0.75, 0.0, 0.0));
    assert_lit(&second, &baseline, Vec3::new(-0.75, 0.0, 0.0));
    assert_ne!(first, second);
    let moved = scene(&[[1_500, 0, 1_000]], 600_000, None);
    let baseline = capture_scene(&context, &moved, &view()).unwrap();
    let image = capture_scene_shadowed(&context, &moved, &view(), settings()).unwrap();
    assert_shadow(&image, &baseline, Vec3::new(0.75, 0.0, 0.0));
    assert_lit(&image, &baseline, Vec3::new(-0.75, 0.0, 0.0));
    renderer
        .set_settings(
            &context,
            DirectionalShadowSettings {
                focus_meters: Vec3::new(20.0, 0.0, 0.0),
                ..settings()
            },
        )
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let outside = target.read_rgba8(&context).unwrap();
    assert_lit(
        &outside,
        &capture_scene(&context, &reversed, &view()).unwrap(),
        Vec3::new(0.75, 0.0, 0.0),
    );
}

#[test]
fn gpu_alpha_cutouts_and_multiple_instances_cast_their_actual_coverage() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000], [1_500, 0, 1_000]], 600_000, None);
    let baseline = capture_scene(&context, &source, &view()).unwrap();
    let image = capture_scene_shadowed(&context, &source, &view(), settings()).unwrap();
    for x in [-0.75, 0.75] {
        assert_shadow(&image, &baseline, Vec3::new(x, 0.0, 0.0));
    }
    let transparent = scene(&[[0, 0, 1_000]], 600_000, Some([0; 4]));
    let image = capture_scene_shadowed(&context, &transparent, &view(), settings()).unwrap();
    let empty = capture_scene(&context, &scene(&[], 600_000, None), &view()).unwrap();
    assert!(
        image == empty,
        "discarded caster must neither draw nor cast a rectangular shadow"
    );
    let half = scene(&[[0, 0, 1_000]], 600_000, Some([255, 255, 0, 0]));
    let baseline = capture_scene(&context, &half, &view()).unwrap();
    let image = capture_scene_shadowed(&context, &half, &view(), settings()).unwrap();
    assert_shadow(&image, &baseline, Vec3::new(-0.93, 0.0, 0.0));
    assert_lit(&image, &baseline, Vec3::new(-0.57, 0.0, 0.0));
}

#[test]
fn gpu_opt_in_rejects_unsupported_features_and_updates_atomically() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[], 600_000, None);
    let mut parts = fixture::effects_parts(600_000);
    parts.water = Some(unsupported_water_body());
    let water = RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry: source.geometry().clone(),
        terrain: None,
        effects: Some(SceneEffects::new(parts).unwrap()),
    })
    .unwrap();
    assert!(matches!(
        shadowed(&context, &water, settings()),
        Err(ShadowError::Draw(DrawError::Frame(
            FrameError::UnsupportedEffect("water requires HDR")
        )))
    ));
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    assert!(
        renderer
            .set_settings(
                &context,
                DirectionalShadowSettings {
                    resolution: 0,
                    ..settings()
                }
            )
            .is_err()
    );
    assert!(matches!(
        renderer.set_effects(&with_cascades(
            source.effects().unwrap(),
            vec![100, 200, 300, 400, 500],
            0
        )),
        Err(ShadowError::UnsupportedCascades)
    ));
    assert!(matches!(
        renderer.set_effects(water.effects().unwrap()),
        Err(ShadowError::Schedule(
            worldrunner_render_post::FrameError::WaterSettings(_)
        ))
    ));
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert!(
        target.read_rgba8(&context).unwrap() == capture_scene(&context, &source, &view()).unwrap(),
        "invalid updates must leave usable old resources and effects"
    );
}

#[test]
fn gpu_shadows_leave_ambient_and_emission_intact_and_bias_is_effective() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let baseline = capture_scene(&context, &source, &view()).unwrap();
    let no_shadow = capture_scene_shadowed(
        &context,
        &source,
        &view(),
        DirectionalShadowSettings {
            depth_bias: 0.9,
            ..settings()
        },
    )
    .unwrap();
    // The shadow shader and the plain shader are different compiled code for the same lighting,
    // so the images agree within the shared path bound rather than byte for byte.
    worldrunner_render_gpu::tolerance_test_support::assert_paths_agree(
        no_shadow.pixels.as_slice(),
        baseline.pixels.as_slice(),
        "explicit large bias must suppress depth occlusion",
    );
    let mut effects = fixture::effects_parts(600_000);
    effects.sun.irradiance_micro = 0;
    let emissive = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: Some(TextureHandle::from_raw(0)),
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .unwrap();
    let source = RenderScene::new(SceneParts {
        resources: SceneResources::new(
            source.resources().textures().to_vec(),
            vec![emissive, source.resources().materials()[1]],
        )
        .unwrap(),
        geometry: source.geometry().clone(),
        terrain: None,
        effects: Some(SceneEffects::new(effects).unwrap()),
    })
    .unwrap();
    let baseline = capture_scene(&context, &source, &view()).unwrap();
    let image = capture_scene_shadowed(&context, &source, &view(), settings()).unwrap();
    worldrunner_render_gpu::tolerance_test_support::assert_paths_agree(
        image.pixels.as_slice(),
        baseline.pixels.as_slice(),
        "shadow visibility must not multiply hemisphere ambient or emission",
    );
    assert!(at(&image, Vec3::new(-0.75, 0.0, 0.0)) > 150);
    assert_ambient_and_emission_match_model(&context, &source, [&image, &baseline]);
}

fn assert_ambient_and_emission_match_model(
    context: &GpuContext,
    source: &RenderScene,
    [image, baseline]: [&RgbaImage; 2],
) {
    // Both renders share lighting.wgsl, so an error there would cancel in the comparison above.
    // Absolute check against the f64 model: no sun, so the ground quad (texel 220, sRGB) shows
    // ambient `albedo * 0.1` plus emission `albedo * texel_r`, where the emission mask is the
    // same sRGB texture (red channel decoded to the same linear value).
    let albedo = lit_model_tests::srgb_decode(220);
    let ambient = albedo * AMBIENT_RADIANCE;
    let point = Vec3::new(-0.75, 0.0, 0.0);
    for (name, rendered) in [("shadowed", image), ("plain", baseline)] {
        lit_model_tests::assert_display_matches_radiance(
            at(rendered, point),
            ambient + albedo * albedo,
            &format!("{name} ambient plus emission"),
        );
    }
    let ambient_only = RenderScene::new(SceneParts {
        resources: SceneResources::new(
            source.resources().textures().to_vec(),
            vec![
                fixture::scene(&[], 600_000, None).resources().materials()[0],
                source.resources().materials()[1],
            ],
        )
        .unwrap(),
        geometry: source.geometry().clone(),
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap();
    let image = capture_scene_shadowed(context, &ambient_only, &view(), settings()).unwrap();
    lit_model_tests::assert_display_matches_radiance(at(&image, point), ambient, "ambient only");
}

/// Hemisphere ambient radiance of the shadow fixture: white sky at 0.1 irradiance.
const AMBIENT_RADIANCE: f64 = 0.1;

fn render_target(
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    context: &GpuContext,
    view: &SceneView,
    target: &OffscreenTarget,
) -> Result<(), ShadowError> {
    render_views(
        renderer,
        scheduler,
        context,
        view,
        crate::compositor::ColorDepth {
            color: &target.color_attachment(),
            depth: &target.depth_attachment(),
        },
    )
}

/// A scheduler with its own scene colour and depth, for a shadowed scene built for
/// [`OffscreenTarget::SCENE_FORMAT`], the route [`capture_scene_shadowed`] takes. Its tone stage
/// applies the scene's exposure while encoding into an [`OffscreenTarget`].
struct HdrScheduler {
    frame: crate::compositor::FrameRenderer,
    color: AttachmentView,
    depth: AttachmentView,
}

impl HdrScheduler {
    fn new(context: &GpuContext, scene: &RenderScene, view: &SceneView) -> Self {
        let frame = crate::offscreen::scheduler::renderer_for_exposure(
            context,
            view.viewport(),
            scene.effects().unwrap().grading().exposure_micro,
        )
        .unwrap();
        let (color, depth) = crate::offscreen::scheduler::scene_attachments(&frame).unwrap();
        Self {
            frame,
            color,
            depth,
        }
    }

    /// Draws one frame and tone-maps it into `target`.
    fn render(
        &mut self,
        renderer: &mut ShadowedScene,
        context: &GpuContext,
        view: &SceneView,
        target: &mut OffscreenTarget,
    ) -> RgbaImage {
        let prepared = context
            .submission()
            .prepare(context.device(), |encoder, _| {
                renderer.encode_with(
                    context,
                    view,
                    crate::compositor::ColorDepth {
                        color: &self.color,
                        depth: &self.depth,
                    },
                    encoder,
                    &mut self.frame,
                )?;
                self.frame.encode_output(encoder, target.color_view())?;
                target.encode_readback(encoder)?;
                Ok::<_, ShadowError>(())
            })
            .unwrap();
        target
            .read_encoded(context, prepared.submit().unwrap().index().unwrap())
            .unwrap()
    }

    /// Tone-maps the scene colour the last frame drew into `target`.
    fn read(&self, context: &GpuContext, target: &mut OffscreenTarget) -> RgbaImage {
        let prepared = context
            .submission()
            .prepare(context.device(), |encoder, _| {
                self.frame.encode_output(encoder, target.color_view())?;
                target.encode_readback(encoder)?;
                Ok::<_, ShadowError>(())
            })
            .unwrap();
        target
            .read_encoded(context, prepared.submit().unwrap().index().unwrap())
            .unwrap()
    }
}

/// A shadowed scene drawing in the HDR scene format.
fn shadowed_hdr(
    context: &GpuContext,
    scene: &RenderScene,
    settings: DirectionalShadowSettings,
) -> Result<ShadowedScene, ShadowError> {
    ShadowedScene::new(
        context,
        PreparedScene::new(scene)?,
        settings,
        ShadowedTarget::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
}

/// Encodes one frame cascaded by completed depth evidence through the host's renderer.
fn encode_depth_fitted(
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    (context, view): (&GpuContext, &SceneView),
    attachments: (&AttachmentView, &AttachmentView),
    encoder: &mut wgpu::CommandEncoder,
    fitting: (
        crate::shadows::sdsm::AdoptedFit,
        worldrunner_render_shadow::RangeFit,
    ),
) -> Result<(), ShadowError> {
    let input = frame::FitInput {
        scheduler,
        fitting: Some(crate::shadows::CascadeFitting {
            range: fitting.0.depth,
            fit: fitting.1,
        }),
    };
    let attachments = crate::compositor::ColorDepth {
        color: attachments.0,
        depth: attachments.1,
    };
    renderer.encode_fitted(context, view, attachments, encoder, input)
}

/// Submits one frame through the host's renderer; a depth-fitted scene fits the next frame.
fn render_views(
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    context: &GpuContext,
    view: &SceneView,
    attachments: crate::compositor::ColorDepth<'_>,
) -> Result<(), ShadowError> {
    if let Some(fitting) = &renderer.depth_fitting {
        let frame = crate::shadows::sdsm::HostFrame {
            source_frame: Some(fitting.next_frame),
            same_frame_capture: false,
            terms: &[],
        };
        renderer.render_depth_fitted_host(context, view, attachments, frame, scheduler)?;
        return Ok(());
    }
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            renderer.encode_with(context, view, attachments, encoder, scheduler)
        })
        .map_err(worldrunner_render_gpu::submission::PrepareError::into_error)?;
    prepared.submit()?.index()?;
    Ok(())
}

mod refresh;
mod shadowed_capture;

fn unsupported_water_body() -> SceneWaterBody {
    SceneWaterBody {
        material: worldrunner_render_plan::SceneWaterSettings::STOCK,
        surface: worldrunner_render_plan::SceneWaterSurface::Rectangle,
        flow_millimeters_per_second: [0; 2],
        height_millimeters: 0,
        color_micro: [50_000, 200_000, 250_000],
        absorption_micro: [300_000, 100_000, 50_000],
        roughness_micro: 200_000,
        east_min_millimeters: 0,
        north_min_millimeters: 0,
        east_extent_millimeters: 1_000,
        north_extent_millimeters: 1_000,
    }
}

mod impostor;

mod water_integrated;

/// The cascade depth array counts under `ResourceClass::ShadowMap` in the scene's authority (a
/// fresh one per test context), follows a resolution change and is released when the scene
/// drops.
#[test]
fn shadow_depth_arrays_count_in_the_census_through_a_resolution_change() {
    use worldrunner_render_gpu::census::ResourceClass;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    let texel_bytes = 4; // Depth32Float
    let layer_bytes = |resolution: u32| u64::from(resolution).pow(2) * texel_bytes;
    let first = census.snapshot().get(ResourceClass::ShadowMap);
    let layers = first / layer_bytes(settings().resolution);
    assert!(
        (1..=4).contains(&layers),
        "{first} bytes is not whole cascade layers"
    );
    assert_eq!(first, layers * layer_bytes(settings().resolution));
    renderer
        .set_settings(
            &context,
            DirectionalShadowSettings {
                resolution: 1024,
                ..settings()
            },
        )
        .unwrap();
    assert_eq!(
        census.snapshot().get(ResourceClass::ShadowMap),
        layers * layer_bytes(1024)
    );
    drop(renderer);
    assert_eq!(census.snapshot().get(ResourceClass::ShadowMap), 0);
}
