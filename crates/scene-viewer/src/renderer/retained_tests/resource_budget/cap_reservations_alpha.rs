use super::*;
use crate::retained::resource_edits::tests::{mesh, texture};
use worldrunner_render_gpu::configuration::ConfigurationError;
use worldrunner_render_plan::TextureHandle;

const MIB: u64 = 1024 * 1024;

pub(super) fn capped(headroom: u64) -> Budgeted {
    capped_scene(source(), headroom)
}

fn capped_scene(scene: RenderScene, headroom: u64) -> Budgeted {
    let held = {
        let open = Budgeted::with_source(scene.clone(), MIB);
        open.baseline + open.reserved()
    };
    let fixture = Budgeted::with_cap(scene, 0, Some(held + headroom));
    fixture.context.submission().census().set_capacity(u64::MAX);
    fixture
}

pub(super) fn large_textures(first: u32, count: u32) -> RetainedUpdate {
    RetainedUpdate::AppendResources(SceneAppend {
        textures: (0..count).map(|_| large_texture()).collect(),
        materials: (first..first + count).map(material_on).collect(),
        meshes: Vec::new(),
    })
}

fn replaced_in_flight() -> Budgeted {
    let mut fixture = capped(9 * MIB);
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
    assert!(fixture.in_flight(), "completion has not been recorded");
    assert!(fixture.reserved() > fixture.resident());
    fixture
}

#[test]
fn an_append_waits_for_replaced_storage_that_is_still_in_flight() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = replaced_in_flight();
    fixture.apply_without_polling(large_textures(3, 1)).unwrap();
    assert_eq!(fixture.scene_storage(), fixture.resident());
    assert_eq!(fixture.reserved(), fixture.resident());
}

#[test]
fn an_append_that_never_fits_is_refused_after_the_wait() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = replaced_in_flight();
    let base = fixture.resident.scene_mut().resource_base();
    let append_bytes = 2 * 4 * MIB;
    // The budget covers the presentation's own targets as well as the scene.
    let required = fixture.baseline + fixture.resident() + append_bytes;
    let budget = fixture.presentation.scheduler.budget().0;
    let error = fixture
        .apply_without_polling(large_textures(3, 2))
        .unwrap_err();
    assert!(
        matches!(
            error,
            crate::ViewerError::Configuration(ConfigurationError::Budget {
                required: actual_required,
                budget: actual_budget,
            }) if (actual_required, actual_budget) == (required, budget)
        ),
        "post-retirement required bytes and configured budget: {error}"
    );
    assert_eq!(fixture.resident.scene_mut().resource_base(), base);
    assert!(fixture.host.preparations_for_test()[0].edit.is_some());
    assert_eq!(fixture.scene_storage(), fixture.resident());
    assert_eq!(fixture.reserved(), fixture.resident());
}

fn alpha_reservation_headroom(scene: &RenderScene) -> (u64, u64) {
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
    (probe.baseline + candidate_upload, candidate_upload)
}

#[test]
fn alpha_settings_use_the_configuration_budget_before_publication() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = reflection_source_with_unused_blend();
    let (headroom, temporary) = alpha_reservation_headroom(&scene);
    let mut fixture = capped_scene(scene.clone(), headroom);
    let before = fixture.presentation.scheduler.generation();
    let ready = fixture.host.ready_generation();
    let active = fixture.reserved();
    let budget = fixture.presentation.scheduler.budget().0;
    let next = scene.effects().unwrap().clone().with_mesh_alpha(true);
    for _ in 0..2 {
        fixture
            .host
            .apply(RetainedUpdate::Settings(Box::new(next.clone())))
            .unwrap();
        let result = fixture.publish();
        assert!(
            matches!(result,
                Err(crate::ViewerError::Configuration(ConfigurationError::Budget {
                    required, budget: limit,
                })) if (required, limit) == (budget + 64 * 64 * 4 * 3, budget)),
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
