//! The diagnostic record of a prepare-from-base: the feed rows since the base by kind, the way
//! the prepare went, and the time of each part of the extraction. It exists only while the
//! update is profiled.
use super::ui_reuse_tests::{
    base_request, fixture, native_session, prepare_from_base, set_text, sprite_handle,
};
use crate::presentation::DisunityPresentation;
use crate::presentation_camera::disunity_presentation_screen;
use crate::{
    graphics_snapshot::{disunity_profile_graphics_update, stop_profile},
    presentation_profile::{
        DisunityPrepareProfile, PrepareProfile, disunity_presentation_prepare_profile,
        read_prepare_profile,
    },
};
use worldrunner_world_simulation::{ComponentDesc, LocalTransform};

const FULL: u32 = 0;
const SAME: u32 = 1;
const CHANGED: u32 = 2;
const UI: u32 = 3;

/// Profiles the calling thread's updates until dropped, so a test never leaks the setting into
/// the next test that runs on the same thread.
struct Profiling;

fn profiling(world: u64) -> Profiling {
    assert_eq!(disunity_profile_graphics_update(world, 1).code, 0);
    Profiling
}

impl Drop for Profiling {
    fn drop(&mut self) {
        stop_profile();
    }
}

fn profile(world: u64) -> DisunityPrepareProfile {
    let mut record = DisunityPrepareProfile::default();
    let result = unsafe { disunity_presentation_prepare_profile(world, &mut record) };
    assert_eq!(result.code, 0);
    record
}

fn ui_counts(world: u64) -> [u64; 3] {
    assert_eq!(size_of::<DisunityPrepareProfile>(), 96);
    let mut typed = PrepareProfile::default();
    assert_eq!(read_prepare_profile(world, &mut typed).code, 0);
    assert_eq!(typed.record, profile(world));
    let c = typed.ui_counts;
    [c.leaf_patches, c.whole_refreshes, c.fallbacks]
}

fn feed_rows(record: &DisunityPrepareProfile) -> [u32; 6] {
    [
        record.feed_objects,
        record.feed_transforms,
        record.feed_renderers,
        record.feed_lights,
        record.feed_cameras,
        record.feed_ui,
    ]
}

fn move_sprite(world: u64) {
    let handle = sprite_handle(world);
    native_session(world, |native| {
        let object = native.component(handle).unwrap().object;
        native
            .set_local_transform(
                object,
                LocalTransform {
                    translation: glam::Vec3::new(1., 0., 0.),
                    ..Default::default()
                },
            )
            .unwrap();
    });
}

fn finish(world: u64) {
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn a_transform_edit_and_a_text_edit_are_counted_by_kind() {
    let world = fixture();
    let _profiling = profiling(world);
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let first = profile(world);
    assert_eq!(ui_counts(world), [0, 1, 0]);
    assert_eq!(first.valid, 1);
    assert_eq!(first.decision, FULL, "no base: the full extraction runs");
    assert_eq!(
        feed_rows(&first),
        [0; 6],
        "no base, so no feed rows to count"
    );
    assert!(first.world_ns > 0 && first.ui_orders_ns > 0 && first.compose_ns > 0);
    assert!(
        first.ui_refresh_ns > 0 && first.ui_assemble_ns > 0,
        "the first prepare refreshed and assembled the UI: {first:?}"
    );
    assert!(first.ui_sync_ns + first.ui_refresh_ns + first.ui_assemble_ns <= first.ui_orders_ns);

    move_sprite(world);
    set_text(world, "AB");
    prepare_from_base(world, &mut request);
    let second = profile(world);
    assert_eq!(second.valid, 1);
    assert_eq!(second.decision, CHANGED);
    assert_eq!(ui_counts(world), [1, 0, 0]);
    assert_eq!(
        feed_rows(&second),
        [0, 1, 0, 0, 0, 1],
        "one transform row and one UI row, in the order object, transform, renderer, light, \
         camera, ui"
    );
    assert!(second.world_ns > 0, "the world picture was extracted again");
    assert!(second.ui_orders_ns > 0 && second.compose_ns > 0);
    finish(world);
}

#[test]
fn a_text_only_edit_reports_ui_and_times_only_the_ui_parts() {
    let world = fixture();
    let _profiling = profiling(world);
    let mut request = base_request();
    prepare_from_base(world, &mut request);

    set_text(world, "AB");
    prepare_from_base(world, &mut request);
    let record = profile(world);
    assert_eq!(record.decision, UI);
    // Editing the text leaves the host’s canvas group unchanged.
    assert_eq!(ui_counts(world), [1, 0, 0]);
    assert_eq!(feed_rows(&record), [0, 0, 0, 0, 0, 1]);
    assert!(record.ui_orders_ns > 0 && record.compose_ns > 0);
    assert!(
        record.ui_refresh_ns > 0 && record.ui_assemble_ns > 0,
        "a UI-only rebuild splits its UI time too: {record:?}"
    );
    assert!(
        record.ui_sync_ns + record.ui_refresh_ns + record.ui_assemble_ns <= record.ui_orders_ns
    );
    assert_eq!(
        (record.world_ns, record.meshes_ns, record.lights_ns),
        (0, 0, 0),
        "a UI rebuild leaves the world picture, meshes and lights alone"
    );
    finish(world);
}

fn screen_at(world: u64, width: u32) -> bool {
    let mut output = DisunityPresentation::default();
    unsafe { disunity_presentation_screen(world, width, 40, 18, &mut output) }.code == 0
}

fn screen(world: u64) -> bool {
    screen_at(world, 80)
}

#[test]
fn profiled_screen_refresh_reports_text_changes_as_screen() {
    let world = fixture();
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let _profiling = profiling(world);
    set_text(world, "AB");
    assert!(screen(world));
    let record = profile(world);
    assert_eq!(record.decision, 4);
    assert_eq!(ui_counts(world), [1, 0, 0]);
    assert_eq!((record.world_ns, record.meshes_ns), (0, 0));
    assert!(record.ui_orders_ns > 0 && record.compose_ns > 0);
    assert_eq!(feed_rows(&record), [0; 6]);
    finish(world);
}

#[test]
fn untouched_profiled_screen_refresh_reports_zero_ui_counts() {
    let world = fixture();
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let _profiling = profiling(world);
    assert!(screen(world));
    assert_eq!(profile(world).decision, 4);
    assert_eq!(ui_counts(world), [0; 3]);
    finish(world);
}

#[test]
fn unprofiled_screen_refresh_clears_the_previous_record() {
    let world = fixture();
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    {
        let _profiling = profiling(world);
        assert!(screen(world));
        assert_eq!(profile(world).decision, 4);
    }
    assert!(screen(world));
    assert_eq!(profile(world), DisunityPrepareProfile::default());
    finish(world);
}

#[test]
fn refused_screen_refresh_clears_the_previous_record() {
    let world = fixture();
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let _profiling = profiling(world);
    assert!(screen(world));
    assert_eq!(profile(world).decision, 4);
    assert!(!screen_at(world, 0));
    assert_eq!(profile(world), DisunityPrepareProfile::default());
    finish(world);
}

#[test]
fn screen_refresh_profile_includes_canvas_rows_and_totals() {
    let world = fixture();
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let canvas_id = {
        let mut store = crate::lock_store();
        let canvas = store
            .session(world)
            .unwrap()
            .native
            .published_components()
            .find_map(|component| {
                matches!(&component.desc, ComponentDesc::Canvas(_)).then_some(component.object)
            })
            .expect("the fixture added a canvas");
        let id = store.allocate_handle().unwrap();
        store.session_mut(world).unwrap().objects.insert(id, canvas);
        id
    };
    let _profiling = profiling(world);
    set_text(world, "AB");
    assert!(screen(world));
    let mut typed = PrepareProfile::default();
    assert_eq!(read_prepare_profile(world, &mut typed).code, 0);
    assert_eq!(typed.ui_canvases, 1);
    assert_eq!(typed.ui_changed.len(), 1);
    assert_eq!(typed.ui_changed[0].handle, canvas_id);
    finish(world);
}

#[test]
fn an_untouched_world_reports_same_with_no_rows_and_no_extraction_time() {
    let world = fixture();
    let _profiling = profiling(world);
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    prepare_from_base(world, &mut request);
    let record = profile(world);
    assert_eq!(record.valid, 1);
    assert_eq!(record.decision, SAME);
    assert_eq!(ui_counts(world), [0; 3]);
    assert_eq!(feed_rows(&record), [0; 6]);
    assert_eq!(
        (
            record.world_ns,
            record.ui_orders_ns,
            record.meshes_ns,
            record.lights_ns,
            record.compose_ns,
            record.ui_sync_ns + record.ui_refresh_ns + record.ui_assemble_ns
        ),
        (0, 0, 0, 0, 0, 0)
    );
    finish(world);
}

#[test]
fn a_prepare_that_is_not_profiled_leaves_no_record() {
    let world = fixture();
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    assert_eq!(profile(world), DisunityPrepareProfile::default());

    {
        let _profiling = profiling(world);
        set_text(world, "AB");
        prepare_from_base(world, &mut request);
        assert_eq!(profile(world).valid, 1);
        assert_eq!(ui_counts(world), [1, 0, 0]);
    }
    move_sprite(world);
    prepare_from_base(world, &mut request);
    assert_eq!(ui_counts(world), [0; 3]);
    assert_eq!(
        profile(world),
        DisunityPrepareProfile::default(),
        "the earlier record does not stand for an unprofiled prepare"
    );
    finish(world);
}
