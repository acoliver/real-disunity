//! Physical reads at a program's position, independent of any device or command encoder.
use super::*;
use crate::{AttachmentDeclaration, AttachmentLoad, PassDeclaration, PassSlot};
use wgpu::TextureAspect::{All, DepthOnly, StencilOnly};

use crate::game_pass_test_support::{game_slot, prefix_declaration};

const DEPTH: ResourceRef = ResourceRef {
    name: "camera depth",
    version: 4,
    mip: 2,
    layer: 3,
};
const KEY: AllocationKey = AllocationKey {
    id: 7,
    generation: 5,
};
const READER: PassEntry = PassEntry::nth(PassSlot::GameProgram, 17);
const CELL: TextureRange = TextureRange::single(2, 3, DepthOnly);

fn writer(slot: PassSlot, occurrence: u32) -> PassDeclaration {
    let mut pass = match slot {
        PassSlot::Game(id) => prefix_declaration(id.pass, occurrence),
        stock => PassDeclaration::nth(stock, occurrence),
    };
    pass.depth = Some(AttachmentDeclaration {
        resource: DEPTH,
        format: wgpu::TextureFormat::Depth32Float,
        size: [4, 4],
        samples: 1,
        load: AttachmentLoad::Load,
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    pass
}

fn resolved(passes: &[PassDeclaration]) -> NativeDepth {
    crate::frame::validate_stock_order(passes, &[]).unwrap();
    NativeDepth::resolve(passes, |resource| {
        assert_eq!(resource, DEPTH);
        Ok(KEY)
    })
    .unwrap()
}

fn refused(result: &Result<(), FrameError>) {
    assert!(
        matches!(
            result,
            Err(FrameError::IncompleteDepth {
                pass: READER,
                resource: DEPTH
            })
        ),
        "got {result:?}"
    );
}

#[test]
fn a_readable_version_between_opaque_writers_is_incomplete() {
    let order = resolved(&[writer(PassSlot::Opaque, 0), writer(PassSlot::Opaque, 1)]);
    order.check(2, READER, KEY, &CELL).unwrap();
    refused(&order.check(1, READER, KEY, &CELL));
}

#[test]
fn a_prefix_completes_depth_only_after_its_last_writer() {
    let order = resolved(&[
        writer(PassSlot::DepthNormalPrepass, 0),
        writer(game_slot("depth-writer", 0), 0),
        writer(PassSlot::Opaque, 0),
    ]);
    order.check(2, READER, KEY, &CELL).unwrap();
    refused(&order.check(1, READER, KEY, &CELL));
}

#[test]
fn only_the_overlapping_depth_cell_of_this_allocation_is_ordered() {
    let order = resolved(&[writer(PassSlot::Opaque, 0)]);
    for other in [
        AllocationKey { id: 8, ..KEY },
        AllocationKey {
            generation: 6,
            ..KEY
        },
    ] {
        order.check(0, READER, other, &CELL).unwrap();
    }
    for other in [
        TextureRange::single(1, 3, All),
        TextureRange::single(2, 4, All),
        TextureRange::single(2, 3, StencilOnly),
    ] {
        order.check(0, READER, KEY, &other).unwrap();
    }
    let whole = TextureRange {
        mips: 0..3,
        layers: 0..4,
        aspect: All,
    };
    refused(&order.check(0, READER, KEY, &whole));
}

#[test]
fn read_only_opaque_is_not_a_writer() {
    let mut tester = writer(PassSlot::Opaque, 1);
    tester.depth.as_mut().unwrap().read_only = true;
    resolved(&[writer(PassSlot::Opaque, 0), tester.clone()])
        .check(1, READER, KEY, &CELL)
        .unwrap();
    resolved(&[tester]).check(0, READER, KEY, &CELL).unwrap();
}

#[test]
fn a_loaded_depth_writer_can_extend_an_incomplete_depth_but_readers_cannot() {
    let order = resolved(&[writer(PassSlot::Opaque, 0), writer(PassSlot::Opaque, 1)]);
    let read = |kind, access| order.check_access(1, READER, (KEY, &CELL), kind, access);
    refused(&read(UseKind::Attachment, AccessMode::Read));
    refused(&read(UseKind::Copy, AccessMode::Read));
    refused(&read(UseKind::Sampled, AccessMode::Read));
    refused(&read(UseKind::Storage, AccessMode::ReadWrite));
    read(UseKind::Attachment, AccessMode::ReadWrite).unwrap();
}

#[test]
fn every_native_reader_is_checked_against_each_prefix_depth_writer() {
    let order = resolved(&[
        writer(PassSlot::DepthNormalPrepass, 0),
        writer(game_slot("depth-writer", 0), 0),
        writer(PassSlot::Opaque, 0),
    ]);
    for reader in [
        PassEntry::nth(PassSlot::GameProgram, 4),
        PassEntry::nth(PassSlot::GameProgram, 5),
    ] {
        order.check(2, reader, KEY, &CELL).unwrap();
        assert!(matches!(
            order.check(1, reader, KEY, &CELL),
            Err(FrameError::IncompleteDepth { pass, resource: DEPTH }) if pass == reader
        ));
        for other in [
            (AllocationKey { id: 8, ..KEY }, &CELL),
            (KEY, &TextureRange::single(1, 3, All)),
            (KEY, &TextureRange::single(2, 4, All)),
            (KEY, &TextureRange::single(2, 3, StencilOnly)),
        ] {
            order.check(1, reader, other.0, other.1).unwrap();
        }
    }
}
