//! Retained renderer tests for settings refusal and mesh-alpha configuration.
use super::resource_edits::large_texture;
use super::*;
use crate::presentation::Presentation;
use crate::renderer::readiness::Streaming;
use crate::retained::resource_edits::tests::{append, material_on};
use crate::{RetainedHost, RetainedUpdate};
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_plan::{SceneAppend, TextureHandle};
use worldrunner_render_scene::pipeline::MATERIAL_UNIFORM_BYTES;

struct Budgeted {
    context: GpuContext,
    host: RetainedHost,
    resident: Resident,
    streaming: Streaming,
    presentation: Presentation,
    baseline: u64,
    support: u64,
}

fn texture_and_mesh_bytes(context: &GpuContext) -> u64 {
    let counted = context.submission().census().snapshot();
    counted.get(ResourceClass::Texture) + counted.get(ResourceClass::Mesh)
}

fn resident_scene_bytes(resident: &mut Resident) -> u64 {
    let statistics = resident.scene_mut().statistics();
    statistics.textures.resident_bytes + statistics.mesh_buffers.resident_bytes
}

/// A presentation configured for the scene's effects, so a rebuild that applies them leaves
/// the targets alone.
fn presentation(context: &GpuContext, source: &RenderScene) -> Presentation {
    let size = Viewport {
        width: 64,
        height: 64,
    };
    context.submission().census().set_capacity(u64::MAX);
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
            capture_pool: crate::CapturePoolPolicy::default(),
            recipes: false,
        },
    )
    .unwrap()
}

impl Budgeted {
    fn new(headroom: u64) -> Self {
        Self::with_source(source(), headroom)
    }

    fn with_source(source: RenderScene, headroom: u64) -> Self {
        let context = pollster::block_on(GpuContext::request_with_features_for_test(
            wgpu::Features::empty(),
        ))
        .unwrap();
        let mut presentation = presentation(&context, &source);
        let baseline = presentation
            .scheduler
            .resident_bytes(&context.device().limits())
            .unwrap();
        let mut resident = super::super::environment::new_resident(
            &context,
            &source,
            None,
            crate::tests::CLAMP,
            &mut presentation,
            &mut crate::renderer::texture_tiers::TextureTiers::default(),
            None,
        )
        .unwrap();
        let census = context.submission().census();
        let resident_bytes = u64::try_from(census.snapshot().total()).unwrap();
        census.set_capacity(resident_bytes + headroom);
        let scene_bytes = resident_scene_bytes(&mut resident);
        let support = texture_and_mesh_bytes(&context) - scene_bytes;
        Self {
            host: RetainedHost::new(source, crate::tests::options()).unwrap(),
            streaming: Streaming::new(None, crate::tests::CLAMP),
            context,
            resident,
            presentation,
            baseline,
            support,
        }
    }

    fn publish(&mut self) -> Result<(), crate::ViewerError> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
        let result = self.publish_until_ready(deadline);
        // Main applies the frame's effects after it, including the restore of a refused edit.
        self.host.apply_render_effects();
        result
    }

    fn publish_until_ready(
        &mut self,
        deadline: std::time::Instant,
    ) -> Result<(), crate::ViewerError> {
        while self.host.ready_generation() != self.host.accepted_generation() {
            self.context.device().poll(wgpu::PollType::Poll).unwrap();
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

    fn apply_without_polling(&mut self, update: RetainedUpdate) -> Result<(), crate::ViewerError> {
        self.host.apply(update).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
        let result = self.publish_until_ready_without_polling(deadline);
        self.host.apply_render_effects();
        result
    }

    fn publish_until_ready_without_polling(
        &mut self,
        deadline: std::time::Instant,
    ) -> Result<(), crate::ViewerError> {
        while self.host.ready_generation() != self.host.accepted_generation() {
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

    fn same_resources(&self) -> RetainedUpdate {
        let scene = self.host.scene();
        RetainedUpdate::Resources {
            resources: scene.resources().clone(),
            meshes: scene.geometry().meshes().to_vec(),
        }
    }

    fn rebuild(&mut self) {
        let update = self.same_resources();
        self.apply(update).unwrap();
    }

    fn rebuild_without_polling(&mut self) {
        let update = self.same_resources();
        self.apply_without_polling(update).unwrap();
    }

    /// Texture bytes the census counts on the device, and those the resident scene reports.
    fn texture_bytes(&mut self) -> (u64, u64) {
        let counted = self.context.submission().census().snapshot();
        (
            counted.get(ResourceClass::Texture),
            self.resident
                .scene_mut()
                .statistics()
                .textures
                .resident_bytes,
        )
    }

    /// Storage the presentation scheduler reserves for scenes, beyond its own targets.
    fn reserved(&self) -> u64 {
        self.presentation
            .scheduler
            .resident_bytes(&self.context.device().limits())
            .unwrap()
            - self.baseline
    }

    /// Texture and mesh bytes of the scene's current contents.
    fn resident(&mut self) -> u64 {
        resident_scene_bytes(&mut self.resident)
    }

    /// Texture and mesh bytes of scene storage still counted by the census.
    fn scene_storage(&self) -> u64 {
        texture_and_mesh_bytes(&self.context) - self.support
    }

    fn in_flight(&self) -> bool {
        let authority = self.context.submission();
        authority.completed_serial() < authority.submitted_serial()
    }

    fn retire(&mut self) {
        self.context.submission().wait_submitted().unwrap();
        self.context
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        self.streaming.collect(u64::MAX);
        self.presentation.scheduler.collect();
        let completed = self.context.submission().completed_serial();
        self.resident
            .scene_mut()
            .collect_completed_resources(completed);
    }
}

fn large_append(texture: u32) -> SceneAppend {
    SceneAppend {
        textures: vec![large_texture()],
        materials: vec![material_on(texture)],
        meshes: Vec::new(),
    }
}

#[test]
fn an_append_one_byte_over_shared_room_stays_pending_until_the_other_owner_releases_it() {
    const TEXTURE: u64 = 4 * 1024 * 1024;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(2 * TEXTURE);
    fixture.retire();
    let census = fixture.context.submission().census().clone();
    let before = census.snapshot();
    let reserved = fixture.reserved();
    let base = fixture.resident.scene_mut().resource_base();
    let generation = fixture.host.ready_generation();
    let request = TEXTURE + MATERIAL_UNIFORM_BYTES as u64;
    let other = census
        .reserve(
            ResourceClass::RenderTarget,
            "other renderer",
            census.free().unwrap() - (request - 1),
        )
        .unwrap();
    let error = fixture
        .apply(RetainedUpdate::AppendResources(large_append(1)))
        .unwrap_err();
    assert!(
        matches!(
            &error,
            crate::ViewerError::Draw(worldrunner_render_scene::draw::DrawError::Memory(refusal))
                if refusal.owner == "scene upload" && refusal.cause.is_none()
                    && refusal.bytes == request && refusal.free == request - 1
        ),
        "{error}"
    );
    assert_eq!(fixture.host.ready_generation(), generation);
    let pending = fixture.host.accepted_generation();
    assert!(pending > generation);
    assert_eq!(fixture.resident.scene_mut().resource_base(), base);
    assert_eq!(fixture.reserved(), reserved);
    assert_eq!(census.snapshot(), before);
    assert_eq!(census.free(), Some(request - 1));

    drop(other);
    fixture.publish().unwrap();
    assert_eq!(fixture.host.ready_generation(), pending);
    assert_eq!(
        fixture.resident.scene_mut().resource_base().textures,
        base.textures + 1
    );
    assert_eq!(fixture.reserved(), reserved + TEXTURE);
}

#[test]
fn the_census_follows_scene_textures_through_append_rebuild_append_and_refusal() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(256 * 1024 * 1024);
    let (initial_counted, initial_scene) = fixture.texture_bytes();
    assert_ne!(initial_scene, 0);

    fixture
        .apply(RetainedUpdate::AppendResources(append()))
        .unwrap();
    fixture.retire();
    let (counted, scene) = fixture.texture_bytes();
    assert!(scene > initial_scene);
    assert_eq!(
        counted - initial_counted,
        scene - initial_scene,
        "first append"
    );

    let owners = fixture.context.submission().census().snapshot();
    let support_bytes = ["placeholder", "empty decal array"]
        .iter()
        .map(|name| {
            owners
                .owners()
                .iter()
                .find(|(owner, _)| owner == name)
                .map_or(0, |(_, bytes)| *bytes)
        })
        .sum::<u64>();
    assert_eq!(
        support_bytes, 8,
        "resident support texture owners: {owners}"
    );
    fixture.rebuild();
    let (both, rebuilt) = fixture.texture_bytes();
    assert_eq!(rebuilt, scene);
    assert_eq!(
        both,
        counted + scene + support_bytes,
        "old and new resident before retirement"
    );
    fixture.retire();
    assert_eq!(
        fixture.texture_bytes(),
        (counted, scene),
        "after retirement"
    );

    fixture
        .apply(RetainedUpdate::AppendResources(large_append(2)))
        .unwrap();
    fixture.retire();
    let (again_counted, again_scene) = fixture.texture_bytes();
    assert!(again_scene > scene);
    assert_eq!(
        again_counted - counted,
        again_scene - scene,
        "second append"
    );
    assert_append_over_capacity_counts_nothing(&mut fixture);
}

fn assert_append_over_capacity_counts_nothing(fixture: &mut Budgeted) {
    let census = fixture.context.submission().census().clone();
    let total = census.snapshot().total();
    census.set_capacity(u64::try_from(total).unwrap() + 1024 * 1024);
    let base = fixture.resident.scene_mut().resource_base();
    let error = fixture
        .apply(RetainedUpdate::AppendResources(large_append(3)))
        .unwrap_err();
    assert!(
        matches!(
            error,
            crate::ViewerError::Draw(worldrunner_render_scene::draw::DrawError::Memory(
                ref refusal
            )) if refusal.bytes > refusal.free
        ),
        "{error}"
    );
    fixture.retire();
    assert_eq!(fixture.resident.scene_mut().resource_base(), base);
    assert_eq!(
        census.snapshot().total(),
        total,
        "a refused append counts nothing"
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
fn alpha_settings_use_the_census_before_publication() {
    use worldrunner_render_gpu::configuration::ConfigurationError;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = reflection_source_with_unused_blend();
    let mut fixture = Budgeted::with_source(scene.clone(), 0);
    let before = fixture.presentation.scheduler.generation();
    let ready = fixture.host.ready_generation();
    let next = scene.effects().unwrap().clone().with_mesh_alpha(true);
    let capacity = fixture.context.submission().census().capacity().unwrap();
    let free = fixture
        .context
        .submission()
        .census()
        .free()
        .expect("census capacity is stated");
    let active = fixture.reserved();
    fixture
        .host
        .apply(RetainedUpdate::Settings(Box::new(next.clone())))
        .unwrap();
    let result = fixture.publish();
    assert!(
        matches!(result,
        Err(ViewerError::Configuration(ConfigurationError::Memory(ref refusal)))
        if refusal.class == worldrunner_render_gpu::census::ResourceClass::RenderTarget
            && refusal.free == free
            && refusal.bytes > refusal.free
            && refusal.bytes <= capacity),
        "{result:?}"
    );
    assert_eq!(fixture.host.scene().effects(), scene.effects());
    assert_eq!(fixture.presentation.scheduler.generation(), before);
    assert!(!fixture.presentation.scheduler.configuration().mesh_alpha);
    assert_eq!(fixture.host.ready_generation(), ready);
    let Resident::Plain(plain) = &fixture.resident else {
        panic!("plain scene")
    };
    assert_eq!(plain.effects.as_ref(), scene.effects());
    assert_eq!(fixture.reserved(), active);
    fixture.retire();
    assert_eq!(fixture.reserved(), active);
    fixture.context.submission().census().set_capacity(u64::MAX);
    let smaller = next.with_mesh_alpha(false);
    fixture
        .host
        .apply(RetainedUpdate::Settings(Box::new(smaller.clone())))
        .unwrap();
    fixture.publish().unwrap();
    assert_eq!(fixture.host.scene().effects(), Some(&smaller));
}

#[test]
fn refused_settings_preserve_published_hide_and_do_not_apply_queued_hide() {
    use worldrunner_render_gpu::configuration::ConfigurationError;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = reflection_source_with_unused_blend();
    let mut fixture = Budgeted::with_source(scene.clone(), u64::MAX / 2);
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
    fixture.retire();
    let total = fixture.context.submission().census().snapshot().total();
    fixture
        .context
        .submission()
        .census()
        .set_capacity(u64::try_from(total).unwrap());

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
        Err(ViewerError::Configuration(ConfigurationError::Memory(ref refusal)))
            if refusal.class == ResourceClass::RenderTarget
    ));
    assert!(!fixture.host.visible_for_test(crate::ObjectId(0)));
    assert!(fixture.host.visible_for_test(crate::ObjectId(1)));
    let handles: Vec<_> = fixture.resident.scene_mut().instance_handles().collect();
    assert!(!fixture.resident.scene_mut().instance(handles[0]).unwrap().1);
    assert!(fixture.resident.scene_mut().instance(handles[1]).unwrap().1);
}

mod alpha_edits;
mod cap;
mod cap_reservations_alpha;
mod shadow_refusal;

mod batches;
mod replacement_tests;
