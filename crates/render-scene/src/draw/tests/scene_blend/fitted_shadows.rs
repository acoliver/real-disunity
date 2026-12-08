use super::*;
use crate::compositor::{ColorDepth, FrameRenderer};
use crate::draw::PreparedScene;
use crate::shadows::sdsm::{AdoptionPolicy, DepthRange, HostFrame, RangeFit, SdsmSettings};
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
