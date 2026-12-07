//! The presentation budget counts the textures and meshes of a resident scene the same way
//! whether they were uploaded with the scene or appended to it, and a full rebuild reserves the
//! rebuilt resource set as a whole.
use super::resource_edits::large_texture;
use super::*;
use crate::presentation::Presentation;
use crate::renderer::readiness::Streaming;
use crate::retained::resource_edits::tests::{append, material_on};
use crate::{RetainedHost, RetainedUpdate};
use worldrunner_render_plan::SceneAppend;

struct Budgeted {
    context: GpuContext,
    host: RetainedHost,
    resident: Resident,
    streaming: Streaming,
    presentation: Presentation,
    baseline: u64,
}

fn scene_bytes_of(context: &GpuContext, source: &RenderScene) -> u64 {
    let mut resident = Resident::new(context, source, None, crate::tests::CLAMP).unwrap();
    resident_payload(&mut resident)
}

fn resident_payload(resident: &mut Resident) -> u64 {
    let statistics = resident.scene_mut().statistics();
    statistics.textures.resident_bytes + statistics.mesh_buffers.resident_bytes
}

/// A presentation configured for the scene's effects, so a rebuild that applies them leaves
/// the targets alone, with `headroom` bytes of budget above its own storage.
fn presentation(context: &GpuContext, source: &RenderScene, headroom: u64) -> Presentation {
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let make = |budget: u64| {
        Presentation::new(
            context,
            COLOR,
            [size, size],
            crate::tests::CLAMP,
            source.effects(),
            &crate::presentation::PresentationPolicy {
                game: crate::GameRendering::default(),
                receiver_gradients:
                    worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
                budget: crate::PresentationBudget(budget).into(),
                capture_pool: crate::CapturePoolPolicy::default(),
                recipes: false,
            },
        )
        .unwrap()
    };
    let own = make(u64::MAX / 2)
        .scheduler
        .resident_bytes(&context.device().limits())
        .unwrap();
    make(own + headroom)
}

impl Budgeted {
    /// `headroom` is the budget left above the presentation's own storage and the initial scene.
    fn new(headroom: u64) -> Self {
        Self::with_source(source(), headroom)
    }

    fn with_source(source: RenderScene, headroom: u64) -> Self {
        let context = pollster::block_on(GpuContext::request_with_features_for_test(
            wgpu::Features::empty(),
        ))
        .unwrap();
        let initial = scene_bytes_of(&context, &source);
        let mut presentation = presentation(&context, &source, initial + headroom);
        let baseline = presentation
            .scheduler
            .resident_bytes(&context.device().limits())
            .unwrap();
        let resident = super::super::environment::new_resident(
            &context,
            &source,
            None,
            crate::tests::CLAMP,
            &mut presentation,
            &mut crate::renderer::texture_tiers::TextureTiers::default(),
        )
        .unwrap();
        Self {
            host: RetainedHost::new(source, crate::tests::options()).unwrap(),
            streaming: Streaming::new(None, crate::tests::CLAMP),
            context,
            resident,
            presentation,
            baseline,
        }
    }

    fn publish(&mut self) -> Result<(), crate::ViewerError> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
        while self.host.ready_generation() != self.host.accepted_generation() {
            self.context.device().poll(wgpu::PollType::Poll).unwrap();
            self.streaming.publish(
                &self.context,
                &mut self.resident,
                &mut self.presentation,
                &mut self.host,
                None,
            )?;
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        Ok(())
    }

    fn apply(&mut self, update: RetainedUpdate) -> Result<(), crate::ViewerError> {
        self.host.apply(update).unwrap();
        self.publish()
    }

    fn rebuild(&mut self) {
        let scene = self.host.scene();
        let update = RetainedUpdate::Resources {
            resources: scene.resources().clone(),
            meshes: scene.geometry().meshes().to_vec(),
        };
        self.apply(update).unwrap();
    }

    /// Storage the presentation budget holds for scenes, beyond its own targets.
    fn reserved(&self) -> u64 {
        self.presentation
            .scheduler
            .resident_bytes(&self.context.device().limits())
            .unwrap()
            - self.baseline
    }

    fn resident(&mut self) -> u64 {
        resident_payload(&mut self.resident)
    }

    fn retire(&mut self) {
        self.context
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        self.streaming.collect(u64::MAX);
        self.presentation.scheduler.collect();
    }
}

#[test]
fn reserved_scene_bytes_equal_the_resident_bytes_through_append_rebuild_append() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(256 * 1024 * 1024);
    let initial = fixture.resident();
    assert_ne!(initial, 0);
    assert_eq!(fixture.reserved(), initial, "the scene as first uploaded");

    fixture
        .apply(RetainedUpdate::AppendResources(append()))
        .unwrap();
    let appended = fixture.resident();
    assert!(appended > initial);
    assert_eq!(fixture.reserved(), appended, "after the first append");

    fixture.rebuild();
    assert_eq!(fixture.resident(), appended);
    assert!(
        fixture.reserved() >= 2 * appended,
        "the retired resident stays reserved until the queue is done with it"
    );
    fixture.retire();
    assert_eq!(fixture.reserved(), appended, "after the rebuild retires");

    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: vec![large_texture()],
            materials: vec![material_on(2)],
            meshes: Vec::new(),
        }))
        .unwrap();
    let again = fixture.resident();
    assert!(again > appended);
    assert_eq!(fixture.reserved(), again, "after the append that follows");
}

#[test]
fn appends_after_a_rebuild_are_admitted_against_the_whole_rebuilt_set() {
    const MIB: u64 = 1024 * 1024;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(9 * MIB);
    let large = |handle| SceneAppend {
        textures: vec![large_texture()],
        materials: vec![material_on(handle)],
        meshes: Vec::new(),
    };
    fixture
        .apply(RetainedUpdate::AppendResources(large(1)))
        .unwrap();
    fixture.rebuild();
    fixture.retire();
    fixture
        .apply(RetainedUpdate::AppendResources(large(2)))
        .unwrap();
    let base = fixture.resident.scene_mut().resource_base();
    let reserved = fixture.reserved();
    let error = fixture
        .apply(RetainedUpdate::AppendResources(large(3)))
        .unwrap_err();
    assert!(
        matches!(
            error,
            crate::ViewerError::Configuration(
                worldrunner_render_gpu::configuration::ConfigurationError::Budget { .. }
            )
        ),
        "{error}"
    );
    assert_eq!(fixture.resident.scene_mut().resource_base(), base);
    assert_eq!(
        fixture.reserved(),
        reserved,
        "a refused append reserves nothing"
    );
}

fn reflection_source_with_unused_blend() -> RenderScene {
    use worldrunner_render_plan::{SceneBlend, SceneBlendKind, SceneSsr};
    let base = source();
    let mut materials = base.resources().materials().to_vec();
    materials.push(
        SceneMaterial::new(SceneMaterialParts {
            albedo: TextureHandle::from_raw(0),
            normal: None,
            roughness_metallic: None,
            ambient_occlusion: None,
            self_illumination: None,
            roughness_micro: 1_000_000,
            metalness_micro: 0,
            alpha_mode: SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight)),
            double_sided: false,
        })
        .unwrap(),
    );
    RenderScene::new(SceneParts {
        resources: SceneResources::new(base.resources().textures().to_vec(), materials).unwrap(),
        geometry: base.geometry().clone(),
        terrain: None,
        effects: Some(
            base.effects()
                .unwrap()
                .clone()
                .with_ssr(SceneSsr {
                    enabled: true,
                    ..Default::default()
                })
                .unwrap(),
        ),
    })
    .unwrap()
}

#[test]
fn first_blend_reserves_reflection_depth_before_publishing_objects() {
    use worldrunner_render_gpu::configuration::ConfigurationError;
    const SNAPSHOT_BYTES: u64 = 64 * 64 * 4 * 3;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for headroom in [0, SNAPSHOT_BYTES] {
        let mut fixture = Budgeted::with_source(reflection_source_with_unused_blend(), headroom);
        let gpu = fixture.resident.scene_mut();
        let original: Vec<_> = gpu
            .instance_handles()
            .map(|handle| gpu.instance(handle).unwrap())
            .collect();
        let reserved = fixture.reserved();
        let ready = fixture.host.ready_generation();
        let id = crate::ObjectId(100);
        let update = RetainedUpdate::Add {
            id,
            object: SceneObject::new(
                SceneTransform::IDENTITY,
                MeshHandle::from_raw(0),
                MaterialHandle::from_raw(1),
            ),
        };
        let result = fixture.apply(update.clone());
        if headroom == 0 {
            let error = result.unwrap_err();
            assert!(
                matches!(error, ViewerError::Configuration(ConfigurationError::Budget { required, budget })
                if required == budget + SNAPSHOT_BYTES),
                "{error}"
            );
            assert_eq!(
                fixture.host.object(id),
                None,
                "refused placement leaked to host"
            );
            assert_same_budget(&fixture.apply(update), &error);
            let gpu = fixture.resident.scene_mut();
            assert_eq!(
                gpu.instance_handles()
                    .map(|h| gpu.instance(h).unwrap())
                    .collect::<Vec<_>>(),
                original
            );
            assert_eq!(fixture.host.ready_generation(), ready);
            assert_eq!(fixture.reserved(), reserved);
            fixture
                .apply(RetainedUpdate::Add {
                    id,
                    object: SceneObject::new(
                        SceneTransform::IDENTITY,
                        MeshHandle::from_raw(0),
                        MaterialHandle::from_raw(0),
                    ),
                })
                .unwrap();
            assert_eq!(fixture.host.ready_generation(), ready + 3);
            assert_eq!(
                fixture.host.object(id).unwrap().material(),
                MaterialHandle::from_raw(0)
            );
        } else {
            result.unwrap();
            assert!(fixture.resident.scene_mut().uses_stock_mesh_alpha());
            assert_eq!(fixture.reserved(), reserved + SNAPSHOT_BYTES);
            fixture.apply(RetainedUpdate::Remove(id)).unwrap();
            fixture.retire();
            assert!(!fixture.resident.scene_mut().uses_stock_mesh_alpha());
            assert_eq!(fixture.reserved(), reserved);
        }
    }
}

#[test]
fn slotted_mesh_replacement_admits_blend_depth_before_upload() {
    use worldrunner_render_gpu::configuration::ConfigurationError;
    use worldrunner_render_plan::SceneLodMaterialSlot;
    const SNAPSHOT_BYTES: u64 = 64 * 64 * 4 * 3;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = reflection_source_with_unused_blend();
    let handle = MeshHandle::from_raw(0);
    let slot = SceneLodMaterialSlot::new(MaterialHandle::from_raw(1), 0..6).unwrap();
    let lod = scene.geometry().meshes()[0].lods()[0]
        .clone()
        .with_material_slots(vec![slot])
        .unwrap();
    let mesh = SceneMesh::new(vec![lod]).unwrap();
    for headroom in [0, SNAPSHOT_BYTES] {
        let mut fixture = Budgeted::with_source(scene.clone(), headroom + 4096);
        let reserved = fixture.reserved();
        let original = fixture.resident();
        let (id, object) = fixture.host.objects().next().unwrap();
        let ready = fixture.host.ready_generation();
        let update = RetainedUpdate::ReplaceMesh {
            handle,
            mesh: mesh.clone(),
        };
        let result = fixture.apply(update.clone());
        if headroom == 0 {
            let error = result.unwrap_err();
            assert!(
                matches!(
                    error,
                    ViewerError::Configuration(ConfigurationError::Budget { .. })
                ),
                "{error}"
            );
            assert_eq!(fixture.host.object(id), Some(object));
            assert_eq!(
                fixture.host.scene().geometry().meshes(),
                scene.geometry().meshes(),
                "refused replacement leaked to host"
            );
            assert_same_budget(&fixture.apply(update), &error);
            assert_eq!(fixture.resident(), original);
            assert_eq!(fixture.reserved(), reserved);
            assert!(!fixture.resident.scene_mut().uses_stock_mesh_alpha());
            fixture
                .apply(RetainedUpdate::ReplaceMesh {
                    handle,
                    mesh: scene.geometry().meshes()[0].clone(),
                })
                .unwrap();
            assert_eq!(fixture.host.ready_generation(), ready + 3);
        } else {
            result.unwrap();
            assert!(fixture.resident.scene_mut().uses_stock_mesh_alpha());
            assert!(fixture.reserved() >= reserved + SNAPSHOT_BYTES);
        }
    }
}

fn assert_same_budget(result: &Result<(), ViewerError>, previous: &ViewerError) {
    use worldrunner_render_gpu::configuration::ConfigurationError::Budget;
    let ViewerError::Configuration(Budget { required, budget }) = previous else {
        panic!("expected budget refusal: {previous}");
    };
    assert!(
        matches!(result, Err(ViewerError::Configuration(Budget { required: r, budget: b }))
        if (r, b) == (required, budget)),
        "{result:?}"
    );
}

#[test]
fn rejected_opaque_settings_leave_the_live_scheduler_unchanged() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = source();
    let old = scene.effects().unwrap();
    let effects = SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: *old.sky(),
        sun: *old.sun(),
        ambient: *old.ambient(),
        shadows: worldrunner_render_plan::SceneShadowCascades::camera_splits(vec![8000], 0)
            .unwrap(),
        ssao: None,
        camera: *old.camera(),
        grading: worldrunner_render_plan::SceneColorGrading {
            exposure_micro: 2_000_000,
            ..*old.grading()
        },
        post: vec![],
        anti_alias: *old.anti_alias(),
    })
    .unwrap();
    let mut host = RetainedHost::new(
        scene,
        crate::ViewerOptions {
            size: [64; 2],
            shadows: Some(
                worldrunner_render_scene::shadows::DirectionalShadowSettings {
                    resolution: 2,
                    ..shadow_settings()
                },
            ),
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let scheduler = &renderer.presentation.scheduler;
    let original = (scheduler.generation(), scheduler.configuration().exposure);
    host.apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    assert!(matches!(
        renderer.publish_retained(&mut host),
        Err(ViewerError::Shadow(
            worldrunner_render_scene::shadows::ShadowError::InvalidSettings
        ))
    ));
    let scheduler = &renderer.presentation.scheduler;
    assert_eq!(
        (scheduler.generation(), scheduler.configuration().exposure),
        original
    );
}
