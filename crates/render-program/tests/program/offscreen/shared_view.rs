//! Lists that carry one view layer: the build packs the view's global blocks
//! once for all of them, and the frame draws the same texels as one whose lists each hold an equal
//! layer of their own.

use std::sync::Arc;

use worldrunner_render_program::ids::RendererId;
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::properties::PropertySet;
use worldrunner_render_program::unity::offscreen::frame::{
    DrawList, DrawRaster, Instances, ListDraw, OffscreenFrame, Record,
};
use worldrunner_render_program::unity::shader::PassSelector;

use super::camera::TARGET;
use super::constants::{globals_rig, quadrants, tint};
use super::lists::whole;
use super::rig::Rig;

fn item(renderer: u64) -> ListDraw {
    ListDraw {
        renderer: RendererId(renderer),
        slot: 0,
        material: None,
        pass: PassSelector::Index(0).into(),
        instances: Instances::Count(1),
        per_draw: PropertyLayer::default().into(),
    }
}

fn list(values: Arc<PropertyLayer>, renderers: [u64; 2]) -> Record {
    Record::Draws(Arc::new(DrawList {
        camera_ui: None,
        raster: DrawRaster::default(),
        target: whole(TARGET),
        values,
        front_face: wgpu::FrontFace::Cw,
        draws: renderers.map(item).to_vec(),
    }))
}

/// Four renderers drawn by two lists, whose views hold the same values. With `shared` the lists
/// hold one allocation; without it each holds its own equal copy. The view carries the tint the
/// pass reads in its global block, so the block depends on the view.
fn two_lists(shared: bool) -> OffscreenFrame {
    let mut frame = quadrants();
    for material in frame.materials.values_mut() {
        material.properties.values = PropertySet::default();
    }
    tint(&mut Arc::make_mut(&mut frame.globals).values, 0.25);
    let mut view = PropertyLayer::default();
    tint(&mut view, 0.75);
    let first = Arc::new(view.clone());
    let second = if shared {
        Arc::clone(&first)
    } else {
        Arc::new(view)
    };
    assert_eq!(Arc::ptr_eq(&first, &second), shared);
    frame.records = vec![list(first, [1, 2]), list(second, [3, 4])];
    frame
}

/// The blocks a cold build of the frame packs and the bytes of the constants it places.
fn build_of(frame: &OffscreenFrame) -> (u64, u64) {
    let mut rig = globals_rig();
    let operations = rig.build(frame).unwrap();
    let bytes = operations.constants_bytes();
    drop(operations);
    (rig.runtime.stats().blocks_packed, bytes)
}

fn image_of(frame: &OffscreenFrame) -> Vec<u8> {
    let mut rig: Rig = globals_rig();
    rig.run(frame, &[(TARGET, 0, 0)]).unwrap().remove(0)
}

#[test]
fn pglobals_block_packs_once_for_lists_sharing_globals_and_view() {
    let (shared_packs, shared_bytes) = build_of(&two_lists(true));
    let (separate_packs, separate_bytes) = build_of(&two_lists(false));
    // One global block and four object blocks, against a global block for each list.
    assert_eq!(shared_packs, 5);
    assert_eq!(separate_packs, 6);
    assert_eq!(
        shared_bytes, separate_bytes,
        "the placed constants are equal"
    );
}

#[test]
fn a_frame_whose_lists_share_a_view_draws_the_texels_of_one_whose_lists_do_not() {
    let shared = image_of(&two_lists(true));
    let separate = image_of(&two_lists(false));
    assert!(shared.iter().any(|byte| *byte != 0), "something was drawn");
    assert_eq!(shared, separate);
}
