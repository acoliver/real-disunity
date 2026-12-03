use super::{
    ColorAttachment, DepthObservation, SlotObservation, exact_color_attachment, exact_live_raster,
    exact_writer_attachment,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RasterId(u8);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Color([f64; 4]);
#[derive(Clone, Copy, Debug, PartialEq)]
enum Load {
    Clear(Color),
    Existing,
    ClearDepth(f32),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Store(bool);

#[test]
fn typed_writer_access_is_exact_write() {
    assert!(super::exact_write_access(Mode::Write, Mode::Write));
    assert!(!super::exact_write_access(Mode::ReadWrite, Mode::Write));
    assert!(!super::exact_write_access(Mode::Read, Mode::Write));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Read,
    Write,
    ReadWrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    Attachment,
    Sampled,
}

#[test]
fn selected_writer_is_exact_stored_attachment_write() {
    assert!(exact_writer_attachment(
        Mode::Write,
        Mode::Write,
        Use::Attachment,
        Use::Attachment,
        true
    ));
    assert!(!exact_writer_attachment(
        Mode::ReadWrite,
        Mode::Write,
        Use::Attachment,
        Use::Attachment,
        true
    ));
    assert!(!exact_writer_attachment(
        Mode::Write,
        Mode::Write,
        Use::Sampled,
        Use::Attachment,
        true
    ));
    assert!(!exact_writer_attachment(
        Mode::Write,
        Mode::Write,
        Use::Attachment,
        Use::Attachment,
        false
    ));
}

fn color_slot(
    view_matches: [bool; 3],
    before: Option<u32>,
    load: Load,
    store: bool,
    resolve: bool,
) -> SlotObservation<ColorAttachment<Load, Store>> {
    SlotObservation::Present(ColorAttachment(
        view_matches,
        before,
        load,
        Store(store),
        resolve,
    ))
}

fn clear_and_store(slot: SlotObservation<ColorAttachment<Load, Store>>) -> bool {
    exact_color_attachment(
        slot,
        &Load::Clear(Color([1.0, 1.0, 0.0, 1.0])),
        &Store(true),
    )
}

fn exact_slot() -> bool {
    clear_and_store(color_slot(
        [true; 3],
        None,
        Load::Clear(Color([1.0, 1.0, 0.0, 1.0])),
        true,
        false,
    ))
}

#[test]
fn accepts_exact_authored_raster_with_one_opaque_yellow_clear_and_no_depth() {
    let id = RasterId(4);
    assert!(exact_live_raster(
        Some(id),
        Some(id),
        id,
        Some(1),
        exact_slot(),
        DepthObservation::Absent,
        1
    ));
}

#[test]
fn rejects_absent_extra_and_hole_color_slots() {
    let id = RasterId(4);
    for count in [None, Some(0), Some(2)] {
        assert!(!exact_live_raster(
            Some(id),
            Some(id),
            id,
            count,
            exact_slot(),
            DepthObservation::Absent,
            1
        ));
    }
    assert!(!clear_and_store(SlotObservation::CollectionUnavailable));
    assert!(!clear_and_store(SlotObservation::SlotAbsent));
}

#[test]
fn rejects_mismatch_of_either_live_raster_id_with_authored_id() {
    let id = RasterId(4);
    let other = RasterId(5);
    assert!(!exact_live_raster(
        Some(other),
        Some(id),
        id,
        Some(1),
        exact_slot(),
        DepthObservation::Absent,
        1
    ));
    assert!(!exact_live_raster(
        Some(id),
        Some(other),
        id,
        Some(1),
        exact_slot(),
        DepthObservation::Absent,
        1
    ));
    assert!(!exact_live_raster(
        None,
        Some(id),
        id,
        Some(1),
        exact_slot(),
        DepthObservation::Absent,
        1
    ));
    assert!(!exact_live_raster(
        Some(id),
        None,
        id,
        Some(1),
        exact_slot(),
        DepthObservation::Absent,
        1
    ));
}

#[test]
fn rejects_depth_presence_and_absent_depth_facts() {
    let id = RasterId(4);
    assert!(!exact_live_raster(
        Some(id),
        Some(id),
        id,
        Some(1),
        exact_slot(),
        DepthObservation::Present,
        1
    ));
    assert!(!exact_live_raster(
        Some(id),
        Some(id),
        id,
        Some(1),
        exact_slot(),
        DepthObservation::Unavailable,
        1
    ));
}

#[test]
fn rejects_clear_alpha_load_discard_and_resolve_mismatches() {
    for load in [
        Load::Clear(Color([0.0, 1.0, 0.0, 1.0])),
        Load::Clear(Color([1.0, 0.0, 0.0, 1.0])),
        Load::Clear(Color([1.0, 1.0, 1.0, 1.0])),
        Load::Clear(Color([1.0, 1.0, 0.0, 0.0])),
        Load::Clear(Color([1.0, 1.0, 0.0, 0.5])),
        Load::Existing,
        Load::ClearDepth(1.0),
    ] {
        assert!(!clear_and_store(color_slot(
            [true; 3], None, load, true, false
        )));
    }
    assert!(!clear_and_store(color_slot(
        [true; 3],
        None,
        Load::Clear(Color([1.0, 1.0, 0.0, 1.0])),
        false,
        false
    )));
    assert!(!clear_and_store(color_slot(
        [true; 3],
        None,
        Load::Clear(Color([1.0, 1.0, 0.0, 1.0])),
        true,
        true
    )));
}

#[test]
fn rejects_prior_version_writer_version_and_view_or_range_aliases() {
    let id = RasterId(4);
    assert!(!clear_and_store(color_slot(
        [true; 3],
        Some(0),
        Load::Clear(Color([1.0, 1.0, 0.0, 1.0])),
        true,
        false
    )));
    for view_matches in [
        [false, true, true],
        [true, false, true],
        [true, true, false],
    ] {
        assert!(!clear_and_store(color_slot(
            view_matches,
            None,
            Load::Clear(Color([1.0, 1.0, 0.0, 1.0])),
            true,
            false
        )));
    }
    for version in [0, 2] {
        assert!(!exact_live_raster(
            Some(id),
            Some(id),
            id,
            Some(1),
            exact_slot(),
            DepthObservation::Absent,
            version
        ));
    }
}
