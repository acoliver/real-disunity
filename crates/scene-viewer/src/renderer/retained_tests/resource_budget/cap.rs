//! The device census admits scene textures and meshes through append, rebuild and replacement.
use super::*;

const MIB: u64 = 1024 * 1024;

/// A fixture whose census leaves `headroom` bytes above its live resources.
fn capped(headroom: u64) -> Budgeted {
    Budgeted::new(headroom)
}

fn resident_payload(fixture: &mut Budgeted) -> u64 {
    let statistics = fixture.resident.scene_mut().statistics();
    statistics.textures.resident_bytes + statistics.mesh_buffers.resident_bytes
}

fn assert_census_refusal(error: &crate::ViewerError) {
    assert!(
        matches!(
            error,
            crate::ViewerError::Draw(worldrunner_render_scene::draw::DrawError::Memory(refusal))
                if refusal.bytes > refusal.free
        ),
        "{error}"
    );
}

fn assert_edit_pending(fixture: &Budgeted, replacement: bool) {
    let preparations = fixture.host.preparations_for_test();
    assert!(preparations.iter().any(|preparation| {
        matches!(
            &preparation.edit,
            Some(crate::retained::resource_edits::PreparedEdit::Replace(_))
                if replacement
        ) || matches!(
            &preparation.edit,
            Some(crate::retained::resource_edits::PreparedEdit::Append(_))
                if !replacement
        )
    }));
}

#[test]
fn census_scene_bytes_equal_the_resident_bytes_through_append_rebuild_append() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped(256 * MIB);
    let initial = resident_payload(&mut fixture);
    assert_ne!(initial, 0);
    assert_eq!(fixture.reserved(), initial, "the scene as first uploaded");

    fixture
        .apply(RetainedUpdate::AppendResources(append()))
        .unwrap();
    let appended = resident_payload(&mut fixture);
    assert!(appended > initial);
    assert_eq!(fixture.reserved(), appended, "after the first append");

    fixture.rebuild();
    assert_eq!(resident_payload(&mut fixture), appended);
    assert!(
        fixture.reserved() >= 2 * appended,
        "the retired resident stays reserved until the queue is done with it"
    );
    fixture.retire();
    assert_eq!(fixture.reserved(), appended, "after the rebuild retires");

    fixture
        .apply(RetainedUpdate::AppendResources(large_append(2)))
        .unwrap();
    let again = resident_payload(&mut fixture);
    assert!(again > appended);
    assert_eq!(fixture.reserved(), again, "after the append that follows");
}

#[test]
fn appends_after_a_rebuild_are_admitted_against_the_whole_census() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped(9 * MIB);
    fixture
        .apply(RetainedUpdate::AppendResources(large_append(1)))
        .unwrap();
    fixture.rebuild();
    fixture.retire();
    fixture
        .apply(RetainedUpdate::AppendResources(large_append(2)))
        .unwrap();
    let base = fixture.resident.scene_mut().resource_base();
    let reserved = fixture.reserved();
    let census = fixture.context.submission().census().clone();
    let free = census.free().unwrap();
    let error = fixture
        .apply(RetainedUpdate::AppendResources(large_append(3)))
        .unwrap_err();
    assert!(
        matches!(
            &error,
            crate::ViewerError::Draw(worldrunner_render_scene::draw::DrawError::Memory(refusal))
                if refusal.bytes == 4 * MIB + MATERIAL_UNIFORM_BYTES as u64 && refusal.free == free
        ),
        "{error}"
    );
    assert_eq!(fixture.resident.scene_mut().resource_base(), base);
    assert_eq!(fixture.reserved(), reserved);
}

#[test]
fn a_replaced_texture_counts_towards_the_census() {
    let replace = || RetainedUpdate::ReplaceTexture {
        handle: TextureHandle::from_raw(0),
        texture: large_texture(),
    };
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped(5 * MIB);
    let before = fixture.reserved();
    fixture.apply(replace()).unwrap();
    assert_eq!(fixture.reserved(), before + 4 * MIB);
    fixture.retire();
    let steady = fixture.reserved();
    let base = fixture.resident.scene_mut().resource_base();
    let statistics = fixture.resident.scene_mut().statistics();
    let census = fixture.context.submission().census().clone();
    let counted = u64::try_from(census.snapshot().total()).unwrap();
    assert!(steady > before);

    assert_census_refusal(&fixture.apply(replace()).unwrap_err());
    assert_edit_pending(&fixture, true);
    assert_eq!(fixture.resident.scene_mut().resource_base(), base);
    assert_eq!(fixture.resident.scene_mut().statistics(), statistics);
    assert_eq!(u64::try_from(census.snapshot().total()).unwrap(), counted);
    assert_eq!(fixture.reserved(), steady);
    fixture.retire();
    assert_eq!(
        fixture.reserved(),
        steady,
        "rejected replacement stays uncounted"
    );
}

#[test]
fn a_census_refusal_keeps_the_edit_pending_without_changing_resident_or_reserved_bytes() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped(1);
    let append = large_append(1);
    let base = fixture.resident.scene_mut().resource_base();
    let statistics = fixture.resident.scene_mut().statistics();
    let census = fixture.context.submission().census().clone();
    let counted = u64::try_from(census.snapshot().total()).unwrap();
    let reserved = fixture.reserved();

    let error = fixture
        .apply(RetainedUpdate::AppendResources(append))
        .unwrap_err();
    assert_census_refusal(&error);
    assert_edit_pending(&fixture, false);
    assert_eq!(fixture.resident.scene_mut().resource_base(), base);
    assert_eq!(fixture.resident.scene_mut().statistics(), statistics);
    assert_eq!(u64::try_from(census.snapshot().total()).unwrap(), counted);
    assert_eq!(fixture.reserved(), reserved);
}

#[test]
fn a_census_refusal_keeps_the_append_pending_for_retry() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped(16 * MIB);
    let census = fixture.context.submission().census().clone();
    let total = u64::try_from(census.snapshot().total()).unwrap();
    census.set_capacity(total);
    let base = fixture.resident.scene_mut().resource_base();
    let statistics = fixture.resident.scene_mut().statistics();
    let reserved = fixture.reserved();

    let error = fixture
        .apply(RetainedUpdate::AppendResources(large_append(1)))
        .unwrap_err();
    assert!(matches!(
        error,
        crate::ViewerError::Draw(worldrunner_render_scene::draw::DrawError::Memory(_))
    ));
    assert_edit_pending(&fixture, false);
    assert_eq!(fixture.resident.scene_mut().resource_base(), base);
    assert_eq!(fixture.resident.scene_mut().statistics(), statistics);
    assert_eq!(u64::try_from(census.snapshot().total()).unwrap(), total);
    assert_eq!(fixture.reserved(), reserved);

    census.set_capacity(u64::MAX);
    fixture.publish().unwrap();
    assert!(fixture.resident.scene_mut().resource_base().textures > base.textures);
}
