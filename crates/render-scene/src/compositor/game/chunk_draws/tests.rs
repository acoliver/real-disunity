use super::prepare_indexed;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn indexed_chunk_preparation_preserves_input_order_and_duplicates() {
    let values = [8, 2, 8, 0, 3];
    let calls = AtomicUsize::new(0);
    let prepared = prepare_indexed(&values, |index, value| {
        calls.fetch_add(1, Ordering::Relaxed);
        (index, *value, worldrunner_jobs::on_worker_thread())
    });

    assert_eq!(
        prepared,
        vec![
            (0, 8, true),
            (1, 2, true),
            (2, 8, true),
            (3, 0, true),
            (4, 3, true),
        ]
    );
    assert_eq!(calls.load(Ordering::Relaxed), values.len());
}

#[test]
fn indexed_chunk_preparation_does_no_work_for_empty_input() {
    let calls = AtomicUsize::new(0);
    let prepared = prepare_indexed::<usize, usize>(&[], |_, value| {
        calls.fetch_add(1, Ordering::Relaxed);
        *value
    });

    assert!(prepared.is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}

#[test]
fn indexed_chunk_preparation_runs_a_single_item_on_a_worker() {
    assert!(!worldrunner_jobs::on_worker_thread());
    let prepared = prepare_indexed(&[17], |_, value| {
        worldrunner_jobs::on_worker_thread() && *value == 17
    });

    assert_eq!(prepared, vec![true]);
}
