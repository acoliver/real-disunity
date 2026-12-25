use super::{
    AccessMode, AuthoredProducer, Backing, CheckedCopyFact, ColorCell, ColorOutput, ColorSlotFact,
    FirstEventKind, LaterOperationFact, NativeIdentity, NativeWriteFact, OperationFact,
    OperationWork, ProducerRefusal, RasterId, StageId, resolve_selected_candidate,
};
use crate::ids::TextureId;
use worldrunner_render_post::contracts::TextureRange;

const SELECTED_BACKING: Backing = Backing {
    allocation_id: 9,
    generation: 4,
};
const NATIVE_IDENTITY: NativeIdentity = NativeIdentity(0xabc);
const ORIGINAL_START: usize = 12;
const SELECTED_ORIGINAL: usize = 12;
const SELECTED_ADMITTED: usize = 15;

fn selected() -> AuthoredProducer {
    AuthoredProducer {
        work_ordinal: 71,
        record_index: 8,
        output: ColorOutput {
            slot: 2,
            texture: TextureId(17),
            mip: 2,
        },
    }
}

fn id(name: &'static str, occurrence: u32) -> RasterId {
    RasterId::new(StageId::new(name, 0), occurrence)
}

fn source_cell(version: u32) -> ColorCell {
    ColorCell {
        texture: TextureId(17),
        backing: SELECTED_BACKING,
        mip: 2,
        layer: 0,
        aspect: wgpu::TextureAspect::All,
        version,
    }
}

fn operations() -> Vec<OperationFact> {
    vec![OperationFact {
        id: id("selected writer", 31),
        source_record: Some(8),
        work: OperationWork::Draws {
            draw_count: 1,
            colors: vec![
                None,
                None,
                Some(ColorSlotFact {
                    cell: source_cell(1),
                    store: wgpu::StoreOp::Store,
                    clears: false,
                    draw_writes: true,
                    resolve: None,
                }),
            ],
        },
    }]
}

fn admitted_indices() -> Vec<usize> {
    (0..12).chain([15, 17, 20]).collect()
}

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

fn checked_copy() -> CheckedCopyFact {
    CheckedCopyFact {
        native_identity: NATIVE_IDENTITY,
        backing: SELECTED_BACKING,
        range: TextureRange {
            mips: 2..3,
            layers: 0..1,
            aspect: wgpu::TextureAspect::All,
        },
        version: 1,
        sample_count: 1,
        origin: wgpu::Origin3d::ZERO,
        extent: extent(8, 8),
        whole_extent: extent(8, 8),
    }
}

fn later(id: RasterId) -> LaterOperationFact {
    LaterOperationFact {
        id,
        copy_source: None,
        native_writes: Vec::new(),
    }
}

fn candidate() -> super::ProducerCandidate {
    resolve_selected_candidate(
        &selected(),
        SELECTED_BACKING,
        NATIVE_IDENTITY,
        &operations(),
        ORIGINAL_START,
        &admitted_indices(),
    )
    .expect("selected authored writer resolves from value facts")
}

#[test]
fn selected_candidate_finishes_with_first_exact_copy_before_later_write() {
    let admitted = admitted_indices();
    let mut calls = 0;
    let result = candidate()
        .finish(
            1,
            |original, compiled| {
                calls += 1;
                match calls {
                    1 => {
                        assert_eq!(original, SELECTED_ORIGINAL + 1);
                        assert_eq!(compiled, 17);
                        let mut first_copy = later(id("copy selected", 42));
                        first_copy.copy_source = Some(checked_copy());
                        Ok(first_copy)
                    }
                    2 => {
                        assert_eq!(original, SELECTED_ORIGINAL + 2);
                        assert_eq!(compiled, 20);
                        let mut overwrite = later(id("later overwrite", 43));
                        overwrite.native_writes.push(NativeWriteFact {
                            native_identity: NATIVE_IDENTITY,
                            backing: SELECTED_BACKING,
                            range: TextureRange {
                                mips: 2..3,
                                layers: 0..1,
                                aspect: wgpu::TextureAspect::All,
                            },
                            access: AccessMode::Write,
                        });
                        Ok(overwrite)
                    }
                    _ => unreachable!("end of the verified roster"),
                }
            },
            &admitted,
        )
        .expect("valid selected candidate and first later consumer");
    assert_eq!(
        calls, 1,
        "the later overwrite must not replace the first copy"
    );

    assert_eq!(result.authored_ordinal, 71);
    assert_eq!(result.record_index, 8);
    assert_eq!(result.producer.operation_index, SELECTED_ORIGINAL);
    assert_eq!(result.producer.id, id("selected writer", 31));
    assert_eq!(result.producer.cell, source_cell(1));
    assert_eq!(result.admitted_index, SELECTED_ADMITTED);
    assert_eq!(result.sample_count, 1);
    assert_eq!(
        result.first_event,
        Some(super::FirstEvent {
            operation_index: SELECTED_ORIGINAL + 1,
            admitted_index: 17,
            id: id("copy selected", 42),
            kind: FirstEventKind::CopySource,
        })
    );
}

#[test]
fn exact_cell_copy_rejects_partial_ranges_origins_versions_and_multisampling() {
    let admitted = admitted_indices();
    for mutate in [
        0, // non-singleton mip range
        1, // non-singleton layer range
        2, // nonzero copy origin
        3, // wrong version
        4, // multisampled source
        5, // extent is a partial region
    ] {
        let result = candidate()
            .finish(
                1,
                move |_, _| {
                    let mut source = checked_copy();
                    match mutate {
                        0 => source.range.mips = 2..4,
                        1 => source.range.layers = 0..3,
                        2 => source.origin.x = 1,
                        3 => source.version = 2,
                        4 => source.sample_count = 4,
                        5 => source.extent = extent(4, 8),
                        _ => unreachable!(),
                    }
                    let mut copy = later(id("partial or mismatched copy", 43));
                    copy.copy_source = Some(source);
                    Ok(copy)
                },
                &admitted,
            )
            .expect("unmatched copy is not a first consumer");
        assert_eq!(result.first_event, None, "case {mutate}");
    }
}

#[test]
fn overlapping_native_alias_write_precedes_copy_even_with_a_different_backing_key() {
    let admitted = admitted_indices();
    let result = candidate()
        .finish(
            1,
            |_, _| {
                let mut operation = later(id("alias write then copy", 44));
                operation.native_writes.push(NativeWriteFact {
                    native_identity: NATIVE_IDENTITY,
                    backing: Backing {
                        allocation_id: 900,
                        generation: 12,
                    },
                    range: TextureRange {
                        mips: 2..3,
                        layers: 0..1,
                        aspect: wgpu::TextureAspect::All,
                    },
                    access: AccessMode::Write,
                });
                operation.copy_source = Some(checked_copy());
                Ok(operation)
            },
            &admitted,
        )
        .expect("native identity and overlap establish the overwrite");
    assert_eq!(
        result.first_event,
        Some(super::FirstEvent {
            operation_index: SELECTED_ORIGINAL + 1,
            admitted_index: 17,
            id: id("alias write then copy", 44),
            kind: FirstEventKind::Overwrite,
        })
    );
}

#[test]
fn nonoverlapping_or_different_native_identity_writes_do_not_claim_overwrite() {
    let admitted = admitted_indices();
    for (native_identity, range) in [
        (
            NATIVE_IDENTITY,
            TextureRange {
                mips: 3..4,
                layers: 0..1,
                aspect: wgpu::TextureAspect::All,
            },
        ),
        (
            NativeIdentity(0xabd),
            TextureRange {
                mips: 2..3,
                layers: 0..1,
                aspect: wgpu::TextureAspect::All,
            },
        ),
    ] {
        let result = candidate()
            .finish(
                1,
                move |_, _| {
                    let mut operation = later(id("irrelevant write", 45));
                    operation.native_writes.push(NativeWriteFact {
                        native_identity,
                        backing: SELECTED_BACKING,
                        range: range.clone(),
                        access: AccessMode::Write,
                    });
                    Ok(operation)
                },
                &admitted,
            )
            .expect("unrelated write is ignored");
        assert_eq!(result.first_event, None);
    }
}

#[test]
fn candidate_rejects_unmapped_selected_positions() {
    let mut unmapped = admitted_indices();
    unmapped.truncate(SELECTED_ORIGINAL);
    assert!(matches!(
        resolve_selected_candidate(
            &selected(),
            SELECTED_BACKING,
            NATIVE_IDENTITY,
            &operations(),
            ORIGINAL_START,
            &unmapped,
        ),
        Err(ProducerRefusal::MissingOperationMap)
    ));
}
