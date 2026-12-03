use super::{
    AuthoredProducer, Backing, ColorOutput, ColorSlotFact, OperationFact, OperationWork,
    ResolveProducerError, resolve_authored_producer,
};
use super::{RasterId, StageId};
use crate::ids::TextureId;

fn selected() -> AuthoredProducer {
    AuthoredProducer {
        work_ordinal: 91,
        record_index: 23,
        output: ColorOutput {
            slot: 2,
            texture: TextureId(41),
            mip: 3,
        },
    }
}

fn backing() -> Backing {
    Backing {
        allocation_id: 17,
        generation: 5,
    }
}

fn operation(work: OperationWork) -> OperationFact {
    OperationFact {
        id: RasterId::new(StageId::new("refusal followup", 0), 6),
        source_record: Some(23),
        work,
    }
}

fn selected_color(resolve: Option<super::ColorCell>) -> ColorSlotFact {
    ColorSlotFact {
        cell: super::ColorCell {
            texture: TextureId(41),
            backing: backing(),
            mip: 3,
            layer: 0,
            aspect: wgpu::TextureAspect::All,
            version: 7,
        },
        store: wgpu::StoreOp::Store,
        clears: false,
        draw_writes: true,
        resolve,
    }
}

#[test]
fn unrelated_work_is_no_color_write_instead_of_unsupported_resolve() {
    assert_eq!(
        resolve_authored_producer(&selected(), backing(), &[operation(OperationWork::Other)],),
        Err(ResolveProducerError::NoColorWrite)
    );
}

#[test]
fn source_cardinality_precedes_work_classification() {
    let selected = selected();
    assert_eq!(
        resolve_authored_producer(&selected, backing(), &[]),
        Err(ResolveProducerError::MissingSource)
    );
    assert_eq!(
        resolve_authored_producer(
            &selected,
            backing(),
            &[
                operation(OperationWork::Other),
                operation(OperationWork::Resolve {
                    source: selected_color(None).cell,
                    destination: selected_color(None).cell,
                }),
            ],
        ),
        Err(ResolveProducerError::AmbiguousSource)
    );
}

#[test]
fn absent_admitted_color_remains_wrong_output_when_slots_are_proven() {
    assert_eq!(
        resolve_authored_producer(
            &selected(),
            backing(),
            &[operation(OperationWork::Draws {
                draw_count: 1,
                colors: vec![None, None, None],
            })],
        ),
        Err(ResolveProducerError::WrongOutput)
    );
}

#[test]
fn selected_attachment_resolve_remains_unsupported() {
    let resolve_target = super::ColorCell {
        texture: TextureId(42),
        backing: backing(),
        mip: 0,
        layer: 0,
        aspect: wgpu::TextureAspect::All,
        version: 1,
    };
    assert_eq!(
        resolve_authored_producer(
            &selected(),
            backing(),
            &[operation(OperationWork::Draws {
                draw_count: 1,
                colors: vec![None, None, Some(selected_color(Some(resolve_target)))],
            })],
        ),
        Err(ResolveProducerError::UnsupportedResolve)
    );
}
