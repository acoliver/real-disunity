use super::*;
use std::time::Duration;

type Meta = Metadata<u32, u32, [u32; 2]>;
const ID: u64 = 13;
const EXPECTED: Meta = Meta {
    frame: 7,
    generation: 3,
    time: Duration::from_millis(100),
    scene: 42,
    history: 2,
    viewport: [65, 64],
};

fn run(
    rows: &[(u64, Option<Meta>)],
    submitted: Option<u64>,
    outstanding: bool,
) -> Result<&(u64, Option<Meta>), Failure> {
    select(
        ID,
        &EXPECTED,
        submitted,
        outstanding,
        rows.iter().map(|row| (row.0, row)),
        |row| row.1,
    )
}

#[test]
fn selects_exact_pending_object_and_ignores_foreign_ids() {
    let rows = [(8, None), (ID, Some(EXPECTED)), (17, Some(EXPECTED))];
    assert!(std::ptr::eq(
        run(&rows, Some(7), true).unwrap(),
        &raw const rows[1]
    ));
    assert_eq!(run(&rows[..1], Some(7), true), Err(Failure::Missing));
}

#[test]
fn rejects_duplicate_by_id_before_frame_or_product_filtering() {
    let rows = [
        (ID, Some(EXPECTED)),
        (
            ID,
            Some(Meta {
                frame: 6,
                ..EXPECTED
            }),
        ),
    ];
    assert_eq!(run(&rows, Some(7), true), Err(Failure::Duplicate));
    let rows = [(ID, None), (ID, Some(EXPECTED))];
    assert_eq!(run(&rows, Some(7), true), Err(Failure::Duplicate));
}

#[test]
fn rejects_unsubmitted_or_other_original_frame() {
    let rows = [(ID, Some(EXPECTED))];
    assert_eq!(run(&rows, None, true), Err(Failure::Submission));
    assert_eq!(run(&rows, Some(8), true), Err(Failure::Submission));
}

#[test]
fn rejects_noncurrent_plain_request() {
    assert_eq!(
        run(&[(ID, Some(EXPECTED))], Some(7), false),
        Err(Failure::Request)
    );
}

#[test]
fn rejects_pending_without_untouched_display_product() {
    assert_eq!(run(&[(ID, None)], Some(7), true), Err(Failure::Product));
}

#[test]
fn exclusive_selector_rejects_foreign_rows_and_accepts_the_only_row() {
    let rows = [(ID, Some(EXPECTED))];
    assert_eq!(
        select_exclusive(
            ID,
            &EXPECTED,
            Some(7),
            true,
            rows.iter().map(|row| (row.0, row)),
            |row| row.1,
        ),
        Ok(&rows[0]),
    );

    let rows = [(ID, Some(EXPECTED)), (ID + 1, Some(EXPECTED))];
    assert_eq!(
        select_exclusive(
            ID,
            &EXPECTED,
            Some(7),
            true,
            rows.iter().map(|row| (row.0, row)),
            |row| row.1,
        ),
        Err(Failure::Extra),
    );
}

#[test]
fn rejects_each_independently_frozen_metadata_mismatch() {
    for wrong in [
        Meta {
            frame: 6,
            ..EXPECTED
        },
        Meta {
            generation: 4,
            ..EXPECTED
        },
        Meta {
            time: Duration::ZERO,
            ..EXPECTED
        },
        Meta {
            scene: 43,
            ..EXPECTED
        },
        Meta {
            history: 0,
            ..EXPECTED
        },
        Meta {
            viewport: [64, 65],
            ..EXPECTED
        },
    ] {
        assert_eq!(
            run(&[(ID, Some(wrong))], Some(7), true),
            Err(Failure::Metadata),
            "{wrong:?}"
        );
    }
}
