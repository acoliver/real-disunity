//! The presentation budget counts the textures and meshes of a resident scene the same way
//! whether they were uploaded with the scene or appended to it, and a full rebuild reserves the
//! rebuilt resource set as a whole.
use super::resource_edits::large_texture;
use super::*;
use crate::presentation::Presentation;
use crate::renderer::readiness::Streaming;
use crate::retained::resource_edits::tests::{append, material_on, mesh, texture};
use crate::{RetainedHost, RetainedUpdate};
use worldrunner_render_plan::{SceneAppend, TextureHandle};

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
            None,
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
        let result = self.publish_until_ready(deadline, true);
        // Main applies the frame's effects after it, including the restore of a refused edit.
        self.host.apply_render_effects();
        result
    }

    fn publish_until_ready(
        &mut self,
        deadline: std::time::Instant,
        polls: bool,
    ) -> Result<(), crate::ViewerError> {
        while self.host.ready_generation() != self.host.accepted_generation() {
            if polls {
                self.context.device().poll(wgpu::PollType::Poll).unwrap();
            }
            self.host.stage_render();
            self.streaming.publish(
                &self.context,
                &mut self.resident,
                &mut self.presentation,
                &mut self.host.render,
                None,
            )?;
            self.host.apply_render_effects();
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        Ok(())
    }

    fn apply(&mut self, update: RetainedUpdate) -> Result<(), crate::ViewerError> {
        self.host.apply(update).unwrap();
        self.publish()
    }

    /// [`Self::apply`] without polling the device, so only the renderer can notice that a
    /// submission has finished.
    fn apply_without_polling(&mut self, update: RetainedUpdate) -> Result<(), crate::ViewerError> {
        self.host.apply(update).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
        let result = self.publish_until_ready(deadline, false);
        self.host.apply_render_effects();
        result
    }

    /// Whether the device has work that is not yet recorded as complete.
    fn in_flight(&self) -> bool {
        let authority = self.context.submission();
        authority.completed_serial() < authority.submitted_serial()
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
        self.context.submission().wait_submitted().unwrap();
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

/// The handles the next appended texture and mesh get.
fn next_handles(fixture: &Budgeted) -> (TextureHandle, MeshHandle) {
    let scene = fixture.host.scene();
    let raw = |len: usize| u32::try_from(len).unwrap();
    (
        TextureHandle::from_raw(raw(scene.resources().textures().len())),
        MeshHandle::from_raw(raw(scene.geometry().meshes().len())),
    )
}

#[test]
fn replaced_texture_and_mesh_release_their_reservations_on_retire() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(256 * 1024 * 1024);
    let (image, shape) = next_handles(&fixture);
    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: vec![large_texture()],
            materials: vec![material_on(image.raw())],
            meshes: vec![mesh(500)],
        }))
        .unwrap();
    let large = fixture.resident();
    assert_eq!(fixture.reserved(), large, "after the append");

    fixture
        .apply(RetainedUpdate::ReplaceTexture {
            handle: image,
            texture: texture(120),
        })
        .unwrap();
    assert!(
        fixture.reserved() > large,
        "the replaced texture stays reserved until the queue is done with it"
    );
    fixture
        .apply(RetainedUpdate::ReplaceMesh {
            handle: shape,
            mesh: mesh(300),
        })
        .unwrap();
    let small = fixture.resident();
    assert!(small < large);
    fixture.retire();
    assert_eq!(
        fixture.reserved(),
        small,
        "after the replaced storage retires"
    );
}

#[test]
fn repeated_replacements_do_not_grow_the_reserved_total() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(256 * 1024 * 1024);
    let (image, shape) = next_handles(&fixture);
    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: vec![texture(200)],
            materials: vec![material_on(image.raw())],
            meshes: vec![mesh(500)],
        }))
        .unwrap();
    let start = fixture.reserved();
    for round in 0..4 {
        for (contents, half) in [(large_texture(), 300), (texture(200), 500)] {
            fixture
                .apply(RetainedUpdate::ReplaceTexture {
                    handle: image,
                    texture: contents,
                })
                .unwrap();
            fixture
                .apply(RetainedUpdate::ReplaceMesh {
                    handle: shape,
                    mesh: mesh(half),
                })
                .unwrap();
            fixture.retire();
            assert_eq!(fixture.reserved(), fixture.resident(), "round {round}");
        }
        assert_eq!(fixture.reserved(), start, "round {round}");
    }
}

/// Appends two squares, which share buffers, and returns the first handle and the bytes of one.
fn append_two_squares(fixture: &mut Budgeted) -> (MeshHandle, u64) {
    let (_, first) = next_handles(fixture);
    let before = fixture.resident();
    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: Vec::new(),
            materials: Vec::new(),
            meshes: vec![mesh(500), mesh(250)],
        }))
        .unwrap();
    (first, (fixture.resident() - before) / 2)
}

/// The device frees the shared buffers of an append when the last of its meshes goes.
#[test]
fn a_replaced_mesh_stays_reserved_while_another_mesh_shares_its_buffers() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(256 * 1024 * 1024);
    let (first, square) = append_two_squares(&mut fixture);
    let appended = fixture.reserved();
    fixture
        .apply(RetainedUpdate::ReplaceMesh {
            handle: first,
            mesh: mesh(300),
        })
        .unwrap();
    fixture.retire();
    assert_eq!(
        fixture.reserved(),
        appended + square,
        "the second mesh still reads the shared buffers"
    );
}

#[test]
fn replacing_every_mesh_of_an_append_releases_its_buffers() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(256 * 1024 * 1024);
    let (first, _) = append_two_squares(&mut fixture);
    let appended = fixture.reserved();
    for round in 0..3 {
        for raw in [first.raw(), first.raw() + 1] {
            fixture
                .apply(RetainedUpdate::ReplaceMesh {
                    handle: MeshHandle::from_raw(raw),
                    mesh: mesh(300),
                })
                .unwrap();
        }
        fixture.retire();
        assert_eq!(fixture.reserved(), appended, "round {round}");
    }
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

/// `count` large textures, each on a material of its own, for a scene that has `first` textures.
fn large_textures(first: u32, count: u32) -> RetainedUpdate {
    RetainedUpdate::AppendResources(SceneAppend {
        textures: (0..count).map(|_| large_texture()).collect(),
        materials: (first..first + count).map(material_on).collect(),
        meshes: Vec::new(),
    })
}

/// Room for two large textures but not three. Two were appended, and the first was then replaced
/// by a texel while a submission was in flight. The submission is empty: the renderer holds
/// replaced storage until every earlier submission completes, whatever each one reads.
fn replaced_in_flight() -> Budgeted {
    let mut fixture = Budgeted::new(9 * 1024 * 1024);
    fixture.apply(large_textures(1, 2)).unwrap();
    fixture.retire();
    let authority = fixture.context.submission();
    authority.submit_commands([]).unwrap();
    authority.wait_submitted().unwrap();
    fixture
        .apply_without_polling(RetainedUpdate::ReplaceTexture {
            handle: TextureHandle::from_raw(1),
            texture: texture(120),
        })
        .unwrap();
    assert!(
        fixture.in_flight(),
        "the earlier submission is not recorded as complete"
    );
    assert!(fixture.reserved() > fixture.resident());
    fixture
}

#[test]
fn an_append_waits_for_replaced_storage_that_is_still_in_flight() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = replaced_in_flight();
    fixture.apply_without_polling(large_textures(3, 1)).unwrap();
    assert_eq!(fixture.reserved(), fixture.resident());
}

#[test]
fn an_append_that_never_fits_is_refused_after_the_wait() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = replaced_in_flight();
    let error = fixture
        .apply_without_polling(large_textures(3, 2))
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
    assert_eq!(
        fixture.reserved(),
        fixture.resident(),
        "the replaced storage is released and the refused append reserves nothing"
    );
}

pub(crate) fn reflection_source_with_unused_blend() -> RenderScene {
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
        host.publish_with(&mut renderer),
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

#[test]
fn unconfigured_blend_edits_leave_host_and_renderer_unchanged() {
    use worldrunner_render_plan::SceneLodMaterialSlot;
    use worldrunner_render_post::FrameError::MeshAlphaNotConfigured;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = reflection_source_with_unused_blend();
    let handle = MeshHandle::from_raw(0);
    let blend = MaterialHandle::from_raw(1);
    let id = crate::ObjectId(100);
    let object = SceneObject::new(SceneTransform::IDENTITY, handle, blend);
    let lod = scene.geometry().meshes()[0].lods()[0].clone();
    let slot = SceneLodMaterialSlot::new(blend, 0..6).unwrap();
    let mesh = SceneMesh::new(vec![lod.with_material_slots(vec![slot]).unwrap()]).unwrap();
    let resources = SceneResources::new(
        scene.resources().textures().to_vec(),
        vec![scene.resources().materials()[1]],
    )
    .unwrap();
    let mut fixture = Budgeted::with_source(scene.clone(), 16 * 1024 * 1024);
    let (existing, _) = fixture.host.objects().next().unwrap();
    let ready = fixture.host.ready_generation();
    let bytes = fixture.reserved();
    let edits = [
        RetainedUpdate::Add { id, object },
        RetainedUpdate::Replace {
            id: existing,
            object,
        },
        RetainedUpdate::Objects(vec![crate::SceneObjectEdit::Add { id, object }]),
        RetainedUpdate::ReplaceMesh {
            handle,
            mesh: mesh.clone(),
        },
        RetainedUpdate::ReplaceResources(worldrunner_render_plan::SceneReplacements {
            textures: Vec::new(),
            meshes: vec![(handle, mesh.clone())],
        }),
        RetainedUpdate::Resources {
            resources: scene.resources().clone(),
            meshes: vec![mesh],
        },
        RetainedUpdate::Resources {
            resources,
            meshes: scene.geometry().meshes().to_vec(),
        },
    ];
    for edit in edits {
        assert!(matches!(
            fixture.host.apply(edit),
            Err(ViewerError::Schedule(MeshAlphaNotConfigured))
        ));
        assert_eq!(fixture.host.object(id), None);
        assert_eq!(
            fixture.host.scene().geometry().meshes(),
            scene.geometry().meshes()
        );
        assert_eq!(
            fixture.host.scene().resources().materials(),
            scene.resources().materials()
        );
        assert_eq!(fixture.host.accepted_generation(), ready);
        assert_eq!(fixture.host.ready_generation(), ready);
        assert_eq!(fixture.reserved(), bytes);
        assert!(!fixture.resident.scene_mut().uses_stock_mesh_alpha());
    }
    let valid = SceneObject::new(
        SceneTransform::IDENTITY,
        handle,
        MaterialHandle::from_raw(0),
    );
    fixture
        .apply(RetainedUpdate::Add { id, object: valid })
        .unwrap();
    assert_eq!(fixture.host.ready_generation(), ready + 1);
    assert_eq!(fixture.host.object(id), Some(valid));
}

#[test]
fn unconfigured_blend_is_a_typed_load_error() {
    use worldrunner_render_post::FrameError::MeshAlphaNotConfigured;
    let scene = reflection_source_with_unused_blend();
    let object = SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(1),
    );
    let scene = scene
        .with_objects_and_effects(vec![object], scene.effects().cloned())
        .unwrap();
    assert!(matches!(
        RetainedHost::new(scene, crate::tests::options()),
        Err(ViewerError::Schedule(MeshAlphaNotConfigured))
    ));
}

#[test]
fn alpha_settings_use_the_configuration_budget_before_publication() {
    use worldrunner_render_gpu::configuration::ConfigurationError;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = reflection_source_with_unused_blend();
    let probe = Budgeted::with_source(scene.clone(), 0);
    let limits = probe.context.device().limits();
    let candidate = worldrunner_render_scene::draw::PreparedScene::new(&scene).unwrap();
    let resident = candidate
        .resident_allocations()
        .merged()
        .validate(&limits)
        .unwrap();
    let transient =
        worldrunner_render_scene::draw::source_environment::transient_allocations(&scene)
            .unwrap()
            .validate(&limits)
            .unwrap();
    let headroom = probe.baseline + resident + transient;
    drop(probe);
    let mut fixture = Budgeted::with_source(scene.clone(), headroom);
    let before = fixture.presentation.scheduler.generation();
    let ready = fixture.host.ready_generation();
    let next = scene.effects().unwrap().clone().with_mesh_alpha(true);
    let budget = fixture.presentation.scheduler.budget().0;
    let active = fixture.reserved();
    for _ in 0..2 {
        fixture
            .host
            .apply(RetainedUpdate::Settings(Box::new(next.clone())))
            .unwrap();
        let result = fixture.publish();
        assert!(
            matches!(result,
            Err(ViewerError::Configuration(ConfigurationError::Budget { required: r, budget: b }))
            if (r, b) == (budget + 64 * 64 * 4 * 3, budget)),
            "{result:?}"
        );
        assert_eq!(fixture.host.preparations_in_flight(), 0);
        assert_eq!(fixture.host.scene().effects(), scene.effects());
        assert_eq!(fixture.presentation.scheduler.generation(), before);
        assert!(!fixture.presentation.scheduler.configuration().mesh_alpha);
        assert_eq!(fixture.host.ready_generation(), ready);
        let Resident::Plain(plain) = &fixture.resident else {
            panic!("plain scene")
        };
        assert_eq!(plain.effects.as_ref(), scene.effects());
        // The refused upload stays charged until its submission completes. Both
        // attempts must start with only the active scene reserved.
        assert_eq!(fixture.reserved(), active + resident + transient);
        fixture.retire();
        assert_eq!(fixture.reserved(), active);
    }
}

#[test]
fn refused_settings_preserve_published_hide_and_do_not_apply_queued_hide() {
    use worldrunner_render_gpu::configuration::ConfigurationError;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = reflection_source_with_unused_blend();
    let probe = Budgeted::with_source(scene.clone(), 0);
    let limits = probe.context.device().limits();
    let candidate = worldrunner_render_scene::draw::PreparedScene::new(&scene).unwrap();
    let resident = candidate
        .resident_allocations()
        .merged()
        .validate(&limits)
        .unwrap();
    let transient =
        worldrunner_render_scene::draw::source_environment::transient_allocations(&scene)
            .unwrap()
            .validate(&limits)
            .unwrap();
    let headroom = probe.baseline + resident + transient;
    drop(probe);
    let mut fixture = Budgeted::with_source(scene.clone(), headroom);
    fixture
        .apply(RetainedUpdate::Objects(vec![crate::SceneObjectEdit::Add {
            id: crate::ObjectId(1),
            object: crate::retained::resource_edits::tests::object(0, 0),
        }]))
        .unwrap();
    fixture
        .apply(RetainedUpdate::Objects(vec![
            crate::SceneObjectEdit::SetVisible {
                id: crate::ObjectId(0),
                visible: false,
            },
        ]))
        .unwrap();

    fixture
        .host
        .apply(RetainedUpdate::Settings(Box::new(
            scene.effects().unwrap().clone().with_mesh_alpha(true),
        )))
        .unwrap();
    fixture
        .host
        .apply(RetainedUpdate::Objects(vec![
            crate::SceneObjectEdit::SetVisible {
                id: crate::ObjectId(1),
                visible: false,
            },
        ]))
        .unwrap();
    assert!(matches!(
        fixture.publish(),
        Err(ViewerError::Configuration(
            ConfigurationError::Budget { .. }
        ))
    ));
    assert!(!fixture.host.visible_for_test(crate::ObjectId(0)));
    assert!(fixture.host.visible_for_test(crate::ObjectId(1)));
    let handles: Vec<_> = fixture.resident.scene_mut().instance_handles().collect();
    assert!(!fixture.resident.scene_mut().instance(handles[0]).unwrap().1);
    assert!(fixture.resident.scene_mut().instance(handles[1]).unwrap().1);
}

mod alpha_edits;
mod batches;
