use super::replacement_tests::{RELEASE_DELAY, while_held};
use super::*;
use crate::retained::resource_edits::tests::{mesh, texture};
use worldrunner_render_gpu::configuration::ConfigurationError;
use worldrunner_render_gpu::test_support::HeldPoller;
use worldrunner_render_plan::TextureHandle;

const MIB: u64 = 1024 * 1024;

pub(super) fn capped(headroom: u64) -> Budgeted {
    capped_scene(source(), headroom)
}

fn capped_scene(scene: RenderScene, headroom: u64) -> Budgeted {
    Budgeted::with_source(scene, headroom)
}

pub(super) fn large_textures(first: u32, count: u32) -> RetainedUpdate {
    RetainedUpdate::AppendResources(SceneAppend {
        textures: (0..count).map(|_| large_texture()).collect(),
        materials: (first..first + count).map(material_on).collect(),
        meshes: Vec::new(),
    })
}

/// A replaced texture whose old storage stays in flight while the returned hold lasts. The hold
/// comes first, because submitting work afterwards could record the replacement's completion.
fn replaced_in_flight() -> (Budgeted, HeldPoller) {
    let mut fixture = capped(9 * MIB);
    fixture.apply(large_textures(1, 2)).unwrap();
    fixture.retire();
    let held = fixture.hold_submitted_work();
    fixture
        .apply_without_polling(RetainedUpdate::ReplaceTexture {
            handle: TextureHandle::from_raw(1),
            texture: texture(120),
        })
        .unwrap();
    assert!(fixture.in_flight(), "completion has not been recorded");
    assert!(fixture.reserved() > fixture.resident());
    (fixture, held)
}

#[test]
fn an_append_waits_for_a_rebuilt_scenes_old_storage_under_the_shared_census() {
    const APPEND_BYTES: u64 = 4 * MIB + MATERIAL_UNIFORM_BYTES as u64;
    const EXTRA_ROOM: u64 = MIB;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(64 * MIB);
    fixture.apply(large_textures(1, 2)).unwrap();
    fixture.retire();

    let census = fixture.context.submission().census().clone();
    let counted = || u64::try_from(census.snapshot().total()).unwrap();
    let one_scene = counted();
    // The rebuild submits work of its own, which would record an earlier completion.
    let held = fixture.hold_submitted_work();
    fixture.rebuild_without_polling();
    let both_scenes = counted();
    let completed = fixture.context.submission().completed_serial();
    let old_scene = fixture.streaming.retired.back().map(|(serial, _)| *serial);

    while_held(held, Some(RELEASE_DELAY), || {
        assert!(
            old_scene.is_some_and(|serial| serial > completed),
            "old rebuilt resident remains retired and in flight"
        );
        // Room for one scene and the append, but not beside the old scene as well.
        let capacity = one_scene + APPEND_BYTES + EXTRA_ROOM;
        assert!(
            both_scenes + APPEND_BYTES > capacity,
            "append does not fit while old resident storage is counted"
        );
        census.set_capacity(capacity);

        let base = fixture.resident.scene_mut().resource_base();
        fixture.apply_without_polling(large_textures(3, 1)).unwrap();
        assert_eq!(
            fixture.resident.scene_mut().resource_base().textures,
            base.textures + 1
        );
        assert_eq!(fixture.scene_storage(), fixture.resident());
    });
}

#[test]
fn an_append_waits_for_rebuilt_storage_when_its_texture_fits_without_its_uniform() {
    const TEXTURE_BYTES: u64 = 4 * MIB;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(64 * MIB);
    fixture.apply(large_textures(1, 2)).unwrap();
    fixture.retire();

    let census = fixture.context.submission().census().clone();
    let held = fixture.hold_submitted_work();
    fixture.rebuild_without_polling();
    let live = u64::try_from(census.snapshot().total()).unwrap();
    let capacity = live + TEXTURE_BYTES;
    let old_scene = fixture.streaming.retired.back().map(|(serial, _)| *serial);
    let completed = fixture.context.submission().completed_serial();
    let generation = fixture.host.accepted_generation();
    assert!(old_scene.is_some_and(|serial| serial > completed));

    while_held(held, Some(RELEASE_DELAY), || {
        census.set_capacity(capacity);
        assert_eq!(u64::try_from(census.snapshot().total()).unwrap(), live);
        assert_eq!(census.free(), Some(TEXTURE_BYTES));
        let base = fixture.resident.scene_mut().resource_base();
        fixture.apply_without_polling(large_textures(3, 1)).unwrap();
        let appended = fixture.resident.scene_mut().resource_base();
        assert_eq!(appended.textures, base.textures + 1);
        assert_eq!(appended.materials, base.materials + 1);
        assert_eq!(fixture.host.accepted_generation(), generation + 1);
        assert_eq!(fixture.host.ready_generation(), generation + 1);
        assert!(fixture.streaming.retired.is_empty());
        assert_eq!(fixture.scene_storage(), fixture.resident());
        assert_eq!(fixture.reserved(), fixture.resident());
    });
}

#[test]
fn an_append_waits_for_replaced_storage_that_is_still_in_flight() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut fixture, held) = replaced_in_flight();
    while_held(held, Some(RELEASE_DELAY), || {
        assert!(
            fixture.in_flight(),
            "the replaced texture is still in flight"
        );
        fixture.apply_without_polling(large_textures(3, 1)).unwrap();
        assert_eq!(fixture.scene_storage(), fixture.resident());
        assert_eq!(fixture.reserved(), fixture.resident());
    });
}

#[test]
fn an_append_that_never_fits_is_refused_after_the_wait() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut fixture, held) = replaced_in_flight();
    // Counts both the replaced texture and its replacement.
    let full = fixture.held();
    while_held(held, Some(RELEASE_DELAY), || {
        assert!(
            fixture.in_flight(),
            "the replaced texture is still in flight"
        );
        let capacity = full - MIB;
        fixture.set_capacity(capacity);
        let retiring = fixture.scene_storage() - fixture.resident();
        let expected_free = capacity - (full - retiring);
        let before = fixture.resident.scene_mut().statistics();
        let base = fixture.resident.scene_mut().resource_base();
        let error = fixture
            .apply_without_polling(large_textures(3, 2))
            .unwrap_err();
        let crate::ViewerError::Draw(worldrunner_render_scene::draw::DrawError::Memory(refusal)) =
            error
        else {
            panic!("the append failed for another reason: {error}");
        };
        assert_eq!(
            (refusal.bytes, refusal.free),
            (8 * MIB + 2 * MATERIAL_UNIFORM_BYTES as u64, expected_free)
        );
        assert!(refusal.bytes > refusal.free);
        assert_eq!(fixture.resident.scene_mut().statistics(), before);
        assert_eq!(fixture.resident.scene_mut().resource_base(), base);
        assert!(fixture.host.preparations_for_test()[0].edit.is_some());
        assert_eq!(fixture.scene_storage(), fixture.resident());
        assert_eq!(fixture.reserved(), fixture.resident());
    });
}

/// Room for a candidate scene and a second set of today's targets, the candidate's bytes and the
/// bytes of those targets.
fn alpha_reservation_headroom(scene: &RenderScene) -> (u64, u64, u64) {
    let probe = Budgeted::with_source(scene.clone(), 0);
    let limits = probe.context.device().limits();
    let candidate = worldrunner_render_scene::draw::PreparedScene::new(scene).unwrap();
    let resident = candidate
        .resident_allocations()
        .merged()
        .validate(&limits)
        .unwrap();
    let transient =
        worldrunner_render_scene::draw::source_environment::transient_allocations(scene)
            .unwrap()
            .validate(&limits)
            .unwrap();
    // capped_scene already covers the live targets and scene. Reconfiguration
    // needs a second target generation beside them, plus the candidate upload.
    let candidate_upload = resident + transient;
    // The census counts no host capture storage, which the scheduler's own total includes.
    let targets = probe
        .presentation
        .scheduler
        .configuration()
        .allocations()
        .gpu_bytes(&limits)
        .unwrap();
    (targets + candidate_upload, candidate_upload, targets)
}

#[test]
fn alpha_settings_use_census_admission_before_publication() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = reflection_source_with_unused_blend();
    let (headroom, temporary, targets) = alpha_reservation_headroom(&scene);
    let mut fixture = capped_scene(scene.clone(), headroom);
    let before = fixture.presentation.scheduler.generation();
    let ready = fixture.host.ready_generation();
    let active = fixture.reserved();
    let census = fixture.context.submission().census().clone();
    let next = scene.effects().unwrap().clone().with_mesh_alpha(true);
    for _ in 0..2 {
        fixture
            .host
            .apply(RetainedUpdate::Settings(Box::new(next.clone())))
            .unwrap();
        let result = fixture.publish();
        // The refused candidate stays counted until it retires below.
        let free = census.free().unwrap();
        assert!(
            matches!(result,
                Err(crate::ViewerError::Configuration(ConfigurationError::Memory(ref refusal)))
                    if refusal.class == ResourceClass::RenderTarget
                        && refusal.free == free
                        && refusal.bytes == targets + 64 * 64 * 4 * 3
                        && refusal.bytes > refusal.free),
            "{result:?}"
        );
        assert_eq!(fixture.host.preparations_in_flight(), 0);
        assert_eq!(fixture.host.scene().effects(), scene.effects());
        assert_eq!(fixture.host.ready_generation(), ready);
        assert_eq!(fixture.presentation.scheduler.generation(), before);
        assert!(!fixture.presentation.scheduler.configuration().mesh_alpha);
        let Resident::Plain(plain) = &fixture.resident else {
            panic!("plain scene")
        };
        assert_eq!(plain.effects.as_ref(), scene.effects());
        assert_eq!(fixture.reserved(), active + temporary);
        fixture.retire();
        assert_eq!(fixture.reserved(), active);
    }
}

fn appended_meshes(fixture: &mut Budgeted) -> (MeshHandle, u64) {
    let first = MeshHandle::from_raw(
        u32::try_from(fixture.host.scene().geometry().meshes().len()).unwrap(),
    );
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

#[test]
fn replaced_texture_and_mesh_release_scheduler_reservations_on_retire() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped(256 * MIB);
    let image = TextureHandle::from_raw(
        u32::try_from(fixture.host.scene().resources().textures().len()).unwrap(),
    );
    let shape = MeshHandle::from_raw(
        u32::try_from(fixture.host.scene().geometry().meshes().len()).unwrap(),
    );
    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: vec![large_texture()],
            materials: vec![material_on(image.raw())],
            meshes: vec![mesh(500)],
        }))
        .unwrap();
    let large = fixture.reserved();
    fixture
        .apply(RetainedUpdate::ReplaceTexture {
            handle: image,
            texture: texture(120),
        })
        .unwrap();
    assert!(fixture.reserved() > large);
    fixture
        .apply(RetainedUpdate::ReplaceMesh {
            handle: shape,
            mesh: mesh(300),
        })
        .unwrap();
    let small = fixture.resident();
    assert!(small < large);
    fixture.retire();
    assert_eq!(fixture.reserved(), small);
}

#[test]
fn repeated_texture_and_mesh_replacements_do_not_grow_reservations() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped(256 * MIB);
    let image = TextureHandle::from_raw(
        u32::try_from(fixture.host.scene().resources().textures().len()).unwrap(),
    );
    let shape = MeshHandle::from_raw(
        u32::try_from(fixture.host.scene().geometry().meshes().len()).unwrap(),
    );
    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: vec![texture(200)],
            materials: vec![material_on(image.raw())],
            meshes: vec![mesh(500)],
        }))
        .unwrap();
    let start = fixture.reserved();
    for (contents, vertices) in [(large_texture(), 300), (texture(200), 500)] {
        fixture
            .apply(RetainedUpdate::ReplaceTexture {
                handle: image,
                texture: contents,
            })
            .unwrap();
        fixture
            .apply(RetainedUpdate::ReplaceMesh {
                handle: shape,
                mesh: mesh(vertices),
            })
            .unwrap();
        fixture.retire();
        assert_eq!(fixture.reserved(), fixture.resident());
    }
    assert_eq!(fixture.reserved(), start);
}

#[test]
fn a_replaced_mesh_stays_reserved_while_another_mesh_shares_its_buffers() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped(256 * MIB);
    let (first, shared) = appended_meshes(&mut fixture);
    let appended = fixture.reserved();
    fixture
        .apply(RetainedUpdate::ReplaceMesh {
            handle: first,
            mesh: mesh(300),
        })
        .unwrap();
    fixture.retire();
    assert_eq!(fixture.reserved(), appended + shared);
}

#[test]
fn replacing_every_mesh_of_an_append_releases_its_shared_buffers() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped(256 * MIB);
    let (first, _) = appended_meshes(&mut fixture);
    let appended = fixture.reserved();
    for raw in [first.raw(), first.raw() + 1] {
        fixture
            .apply(RetainedUpdate::ReplaceMesh {
                handle: MeshHandle::from_raw(raw),
                mesh: mesh(300),
            })
            .unwrap();
    }
    fixture.retire();
    assert_eq!(fixture.reserved(), appended);
}
