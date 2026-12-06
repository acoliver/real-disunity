use super::*;

#[derive(Clone, Copy)]
struct RosterRow {
    invocation: u64,
    ordinal: usize,
    kind: NativeOperationKind,
}

impl TraceRowIdentity for RosterRow {
    fn invocation(&self) -> u64 {
        self.invocation
    }

    fn ordinal(&self) -> usize {
        self.ordinal
    }

    fn kind(&self) -> NativeOperationKind {
        self.kind
    }
}

fn roster_entry(index: usize, id: RasterId, readback_order: Option<usize>) -> AdmittedRosterEntry {
    AdmittedRosterEntry {
        original_index: index,
        id,
        readback_order,
    }
}

fn writer_id() -> RasterId {
    RasterId::new(
        worldrunner_render_post::StageId::new("offscreen clear", 0),
        4,
    )
}

fn readback_id() -> RasterId {
    RasterId::new(
        worldrunner_render_post::StageId::new("offscreen readback", 0),
        5,
    )
}

fn joined_rows() -> [RosterRow; 6] {
    std::array::from_fn(|index| RosterRow {
        invocation: 7,
        ordinal: index,
        kind: if index == 5 {
            NativeOperationKind::ReadbackTexture
        } else {
            NativeOperationKind::Draws
        },
    })
}

fn joined_roster() -> [AdmittedRosterEntry; 6] {
    std::array::from_fn(|index| {
        let id = match index {
            4 => writer_id(),
            5 => readback_id(),
            _ => RasterId::new(
                worldrunner_render_post::StageId::new("other stage", 0),
                u32::try_from(index).expect("six roster entries fit in u32"),
            ),
        };
        roster_entry(index, id, (index == 5).then_some(0))
    })
}

#[test]
fn selects_writer_and_only_original_order_zero_readback_from_coherent_roster() {
    assert_eq!(
        select_join_positions(&joined_rows(), &joined_roster(), writer_id(), 4),
        Ok((4, 5))
    );
}

#[test]
fn rejects_foreign_invocation_even_when_ordinals_and_roster_match() {
    let mut rows = joined_rows();
    rows[5].invocation = 8;
    assert_eq!(
        select_join_positions(&rows, &joined_roster(), writer_id(), 4),
        Err(Error::TraceRosterMismatch)
    );
}

#[test]
fn rejects_extra_typed_readback_even_when_it_has_a_later_order() {
    let mut rows = Vec::from(joined_rows());
    rows.push(RosterRow {
        invocation: 7,
        ordinal: 6,
        kind: NativeOperationKind::ReadbackTexture,
    });
    let mut roster = Vec::from(joined_roster());
    roster.push(roster_entry(
        6,
        RasterId::new(
            worldrunner_render_post::StageId::new("offscreen readback", 0),
            6,
        ),
        Some(1),
    ));
    assert_eq!(
        select_join_positions(&rows, &roster, writer_id(), 4),
        Err(Error::TraceRosterMismatch)
    );
}

#[test]
fn rejects_missing_duplicate_and_reordered_readbacks() {
    let mut missing_rows = joined_rows();
    missing_rows[5].kind = NativeOperationKind::Draws;
    let mut missing_roster = joined_roster();
    missing_roster[5].readback_order = None;
    assert_eq!(
        select_join_positions(&missing_rows, &missing_roster, writer_id(), 4),
        Err(Error::MissingOrderZeroReadback)
    );

    let mut duplicate_rows = Vec::from(joined_rows());
    duplicate_rows.push(RosterRow {
        invocation: 7,
        ordinal: 6,
        kind: NativeOperationKind::ReadbackTexture,
    });
    let mut duplicate_roster = Vec::from(joined_roster());
    duplicate_roster.push(roster_entry(
        6,
        RasterId::new(
            worldrunner_render_post::StageId::new("offscreen readback", 0),
            6,
        ),
        Some(0),
    ));
    assert_eq!(
        select_join_positions(&duplicate_rows, &duplicate_roster, writer_id(), 4),
        Err(Error::TraceRosterMismatch)
    );

    let mut reordered = joined_rows();
    reordered[5].ordinal = 4;
    assert_eq!(
        select_join_positions(&reordered, &joined_roster(), writer_id(), 4),
        Err(Error::TraceRosterMismatch)
    );
}

#[test]
fn rejects_cross_substituted_and_coherently_wrong_role_ids() {
    let mut swapped = joined_roster();
    swapped.swap(4, 5);
    assert_eq!(
        select_join_positions(&joined_rows(), &swapped, writer_id(), 4),
        Err(Error::TraceRosterMismatch)
    );

    for wrong in [
        RasterId::new(worldrunner_render_post::StageId::new("other stage", 0), 5),
        RasterId::new(
            worldrunner_render_post::StageId::new("offscreen readback", 1),
            5,
        ),
        RasterId::new(
            worldrunner_render_post::StageId::new("offscreen readback", 0),
            4,
        ),
    ] {
        let mut roster = joined_roster();
        roster[5].id = wrong;
        assert_eq!(
            select_join_positions(&joined_rows(), &roster, writer_id(), 4),
            Err(Error::WrongReadbackOccurrence)
        );
    }

    let mut wrong_writer = joined_roster();
    wrong_writer[4].id = RasterId::new(
        worldrunner_render_post::StageId::new("offscreen clear", 0),
        3,
    );
    assert_eq!(
        select_join_positions(&joined_rows(), &wrong_writer, writer_id(), 4),
        Err(Error::MissingAuthoredWriter)
    );
}

#[test]
fn rejects_duplicate_writer_and_invalid_authored_writer_identity() {
    let mut duplicate = joined_roster();
    duplicate[3].id = writer_id();
    assert_eq!(
        select_join_positions(&joined_rows(), &duplicate, writer_id(), 4),
        Err(Error::DuplicateAuthoredWriter)
    );
    assert_eq!(
        verify_writer_identity(writer_id(), 3),
        Err(Error::WrongAuthoredWriterIdentity)
    );
    let wrong_stage = RasterId::new(worldrunner_render_post::StageId::new("other stage", 0), 4);
    assert_eq!(
        verify_writer_identity(wrong_stage, 4),
        Err(Error::WrongAuthoredWriterIdentity)
    );
}
