use super::*;
use crate::compositor::{ColorDepth, FrameRenderer};
use crate::draw::PreparedScene;
use crate::shadows::sdsm::{
    AdoptedFit, AdoptionPolicy, DepthRange, HostFrame, RangeFit, SdsmSettings,
};
use crate::shadows::{DirectionalShadowSettings, ShadowedScene, ShadowedTarget};
use worldrunner_render_plan::SceneSsr;
use worldrunner_render_post::{AttachmentView, ResourceRef, ToneMap};

pub(super) fn source(depth_write: bool, caster: bool, reflections: bool) -> RenderScene {
    let pane = Surface {
        mode: SceneAlphaMode::Blend(SceneBlend {
            depth_write,
            ..SceneBlend::new(SceneBlendKind::Straight)
        }),
        ..blend(WHITE, 0, SceneBlendKind::Straight)
    };
    let block = Surface {
        mesh: 2,
        ..opaque(WHITE, 3000)
    };
    let base = fixture(&[pane, block], true);
    let mut objects = base.geometry().objects()[..1].to_vec();
    if caster {
        objects.push(SceneObject::new(
            SceneTransform::from_uniform_scale([4000, 0, 3000], MICRO),
            MeshHandle::from_raw(2),
            MaterialHandle::from_raw(1),
        ));
    }
    let mut effects = effect_parts();
    effects.sky = *base.effects().unwrap().sky();
    effects.sun.direction = SceneDirection::new([800_000, 0, 600_000]).unwrap();
    effects.sun.irradiance_micro = 2_000_000;
    effects.shadows = SceneShadowCascades::new(vec![8_000], 0).unwrap();
    RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: SceneGeometry::new(base.geometry().meshes().to_vec(), objects).unwrap(),
        terrain: None,
        effects: Some(
            SceneEffects::new(effects)
                .unwrap()
                .with_ssr(SceneSsr {
                    enabled: reflections,
                    ..Default::default()
                })
                .unwrap(),
        ),
    })
    .unwrap()
}

pub(super) fn fitted_scene(context: &GpuContext, scene: &RenderScene) -> ShadowedScene {
    let mut shadow = ShadowedScene::new(
        context,
        PreparedScene::new(scene).unwrap(),
        DirectionalShadowSettings {
            focus_meters: glam::Vec3::ZERO,
            half_extent_meters: 8.0,
            depth_half_extent_meters: 8.0,
            resolution: 512,
            depth_bias: 0.001,
            normal_bias_meters: 0.01,
            refresh_policy: worldrunner_render_shadow::CascadeRefreshPolicy::default(),
        },
        ShadowedTarget::new(SCENE_FORMAT, 1),
    )
    .unwrap();
    shadow
        .set_depth_fitting(
            context,
            Some(SdsmSettings {
                policy: AdoptionPolicy::SameFrameCapture,
                range: RangeFit {
                    near_step: 0.1,
                    far_step: 0.5,
                    minimum_span: 0.5,
                    minimum_span_policy: worldrunner_render_shadow::MinimumSpanPolicy::default(),
                    active_maximum: None,
                    split_lambda: 0.5,
                    split_policy: worldrunner_render_shadow::SplitPolicy::default(),
                },
            }),
        )
        .unwrap();
    shadow
}

fn fitted_center(context: &GpuContext, scene: &RenderScene) -> [f32; 4] {
    let mut frame = FrameRenderer::hdr(
        context,
        [TARGET; 2],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    let mut shadow = fitted_scene(context, scene);
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        frame.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        frame.targets().depth().texture(),
    )
    .unwrap();
    let pose = CameraPose {
        eye_millimeters: [0, -1000, 6000],
        target_millimeters: [0, 0, 0],
    };
    let fit = shadow
        .render_depth_fitted_host(
            context,
            &view(pose, TARGET),
            ColorDepth {
                color: &color,
                depth: &depth,
            },
            HostFrame {
                source_frame: Some(0),
                same_frame_capture: true,
                terms: &[],
            },
            &mut frame,
        )
        .unwrap()
        .fit
        .unwrap();
    let DepthRange::Receivers { near, far } = fit.depth else {
        panic!("pane missing from receiver fit")
    };
    assert!(near < 37.0_f32.sqrt() && far > 37.0_f32.sqrt(), "{fit:?}");
    regressions::read_center(context, frame.targets().texture())
}

#[test]
fn sdsm_off_camera_caster_shadows_the_only_visible_receiver_a_blended_pane() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for depth_write in [false, true] {
        let lit = fitted_center(&context, &source(depth_write, false, false));
        let shaded = fitted_center(&context, &source(depth_write, true, false));
        assert!(
            lit[0] > shaded[0] + 0.06,
            "{lit:?} vs {shaded:?}, depth write={depth_write}"
        );
    }
}

#[test]
fn sdsm_with_reflections_captures_the_first_blended_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let lit = fitted_center(&context, &source(true, false, true));
    let shaded = fitted_center(&context, &source(true, true, true));
    assert!(lit[0] > shaded[0] + 0.06, "{lit:?} vs {shaded:?}");
}

#[test]
fn scene_blend_opaque_shadowed_ssr_skips_alpha_work_on_cold_and_cached_frames() {
    use worldrunner_render_plan::SceneLodMaterialSlot;

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let base = source(false, true, true);
    let opaque = MaterialHandle::from_raw(1);
    let mut scene = base
        .with_objects_and_effects(
            vec![
                SceneObject::new(identity(), MeshHandle::from_raw(0), opaque),
                SceneObject::new(
                    SceneTransform::from_uniform_scale([0, 0, 2000], MICRO),
                    MeshHandle::from_raw(2),
                    opaque,
                ),
            ],
            base.effects().cloned(),
        )
        .unwrap();
    let level = scene.geometry().meshes()[2].lods()[0].clone();
    let index_count = u32::try_from(level.indices().len()).unwrap();
    let slot = SceneLodMaterialSlot::new(opaque, 0..index_count).unwrap();
    scene
        .replace_mesh(
            MeshHandle::from_raw(2),
            SceneMesh::new(vec![level.with_material_slots(vec![slot]).unwrap()]).unwrap(),
        )
        .unwrap();
    let mut shadow = fitted_scene(&context, &scene);
    assert!(!shadow.scene_mut().uses_stock_mesh_alpha());
    let mut frame = FrameRenderer::hdr(
        &context,
        [TARGET; 2],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        frame.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        frame.targets().depth().texture(),
    )
    .unwrap();
    let view = view(overhead_pose(), TARGET);
    crate::blend_work_tests::take();
    for _ in 0..4 {
        let mut encoder = context.submission().begin(context.device()).unwrap();
        shadow
            .encode_with(
                &context,
                &view,
                ColorDepth {
                    color: &color,
                    depth: &depth,
                },
                &mut encoder,
                &mut frame,
            )
            .unwrap();
        encoder.finish().submit().unwrap();
    }
    assert!(frame.stock_plan_statistics().reuses > 0);
    assert_eq!(
        crate::blend_work_tests::take(),
        [0; 4],
        "alpha draw filters, cold pair filters, alpha shadow read lists, alpha pass scans"
    );
}

fn separated_receivers(caster: bool) -> RenderScene {
    let base = source(false, caster, false);
    let mut objects = base.geometry().objects().to_vec();
    // Move the pane off the center sample and well in front of the opaque quad.
    objects[0] = SceneObject::new(
        SceneTransform::from_uniform_scale([-700, 0, 4000], 250_000),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    objects.push(SceneObject::new(
        identity(),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(1),
    ));
    base.with_objects_and_effects(objects, base.effects().cloned())
        .unwrap()
}

struct DelayedFrames<'a> {
    context: &'a GpuContext,
    frame: FrameRenderer,
    shadow: ShadowedScene,
    view: SceneView,
    color: AttachmentView,
    depth: AttachmentView,
}

impl<'a> DelayedFrames<'a> {
    fn new(context: &'a GpuContext, scene: &RenderScene, policy: Option<AdoptionPolicy>) -> Self {
        let frame = FrameRenderer::hdr(
            context,
            [TARGET; 2],
            COLOR_FORMAT,
            1,
            ToneMap::Reinhard,
            scene.effects(),
        )
        .unwrap();
        let mut shadow = fitted_scene(context, scene);
        let initial = shadow.depth_fitting_settings().unwrap();
        shadow
            .set_depth_fitting(
                context,
                policy.map(|policy| SdsmSettings { policy, ..initial }),
            )
            .unwrap();
        let color = AttachmentView::new(
            ResourceRef::new("scene color"),
            frame.targets().scene().texture(),
        )
        .unwrap();
        let depth = AttachmentView::new(
            ResourceRef::new("scene depth"),
            frame.targets().depth().texture(),
        )
        .unwrap();
        let view = view(
            CameraPose {
                eye_millimeters: [0, -1000, 6000],
                target_millimeters: [0, 0, 0],
            },
            TARGET,
        );
        Self {
            context,
            frame,
            shadow,
            view,
            color,
            depth,
        }
    }

    fn render(&mut self) -> (Option<AdoptedFit>, f32) {
        let context = self.context;
        let attachments = ColorDepth {
            color: &self.color,
            depth: &self.depth,
        };
        let fit = if self.shadow.depth_fitting_settings().is_some() {
            self.shadow
                .render_depth_fitted_host(
                    context,
                    &self.view,
                    attachments,
                    HostFrame {
                        source_frame: None,
                        same_frame_capture: false,
                        terms: &[],
                    },
                    &mut self.frame,
                )
                .unwrap()
                .fit
        } else {
            let mut encoder = context.submission().begin(context.device()).unwrap();
            self.shadow
                .encode_with(
                    context,
                    &self.view,
                    attachments,
                    &mut encoder,
                    &mut self.frame,
                )
                .unwrap();
            encoder.finish().submit().unwrap();
            None
        };
        // The readback drains this submission before the next frame polls the reduction.
        let center = regressions::read_center(context, self.frame.targets().texture());
        (fit, center[0])
    }
}

const INTERACTIVE: AdoptionPolicy = AdoptionPolicy::Interactive {
    latency_frames: 1,
    contraction_frames: 0,
};

#[test]
fn sdsm_delayed_blend_keeps_far_opaque_shadow_until_adoption_and_after_reset() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = separated_receivers(true);
    let (_, shaded) = DelayedFrames::new(&context, &scene, None).render();
    let (_, lit) = DelayedFrames::new(&context, &separated_receivers(false), None).render();
    assert!(
        lit > shaded + 0.06,
        "declared cascades must shadow the far receiver: {shaded} vs {lit}"
    );
    for policy in [
        INTERACTIVE,
        AdoptionPolicy::QuantizedPerBound {
            latency_frames: 1,
            contraction_delay: std::time::Duration::ZERO,
        },
    ] {
        let mut frames = DelayedFrames::new(&context, &scene, Some(policy));
        let (first, center) = frames.render();
        assert!(
            (center - shaded).abs() < 0.01,
            "first frame lost the far opaque shadow ({policy:?}): first={center}, declared={shaded}, caster-off={lit}, fit={first:?}"
        );
        assert_eq!(first, None);
        assert_eq!(frames.shadow.last_depth_fit(), None);
        let (second, center) = frames.render();
        let second = second.expect("frame 1 adopts the opaque reduction from frame 0");
        assert_eq!((second.source_frame, second.adopted_frame), (0, 1));
        assert!(
            matches!(second.depth, DepthRange::Receivers { near, far } if near < 3.0 && far > 6.0),
            "{second:?}"
        );
        assert!(
            lit > center + 0.06,
            "adopted union lost the far opaque shadow: {center} vs {lit}"
        );
        frames.shadow.reset_camera_history();
        let (reset, center) = frames.render();
        assert!(
            (center - shaded).abs() < 0.01,
            "reset frame lost the far opaque shadow: {center} vs {shaded}"
        );
        assert_eq!(reset, None);
        assert_eq!(frames.shadow.last_depth_fit(), None);
    }
}

#[test]
fn sdsm_delayed_empty_opaque_result_still_fits_blend_only_receivers() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = source(false, true, false);
    let mut frames = DelayedFrames::new(&context, &scene, Some(INTERACTIVE));
    // The off-camera caster leaves the opaque reduction empty.
    let (first, _) = frames.render();
    let (second, shaded) = frames.render();
    let second = second.expect("completed empty opaque reduction still adopts a fit");
    assert_eq!((second.source_frame, second.adopted_frame), (0, 1));
    assert!(
        matches!(second.depth, DepthRange::Receivers { near, far } if near < 37.0_f32.sqrt() && far > 37.0_f32.sqrt()),
        "{second:?}"
    );
    let (_, lit) = DelayedFrames::new(&context, &source(false, false, false), None).render();
    assert!(
        lit > shaded + 0.06,
        "the blend-only fit lost its shadow: {shaded} vs {lit}"
    );
    assert_eq!(
        first, None,
        "a pending reduction is different from completed empty depth"
    );
}
