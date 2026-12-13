use super::*;
use crate::PassSlot;

#[test]
fn records_keep_plan_order_and_the_entry_each_was_drawn_in() {
    let mut records = DrawRecords::default();
    let entries = [
        PassEntry::new(PassSlot::ShadowCasters(0)),
        PassEntry::new(PassSlot::DepthNormalPrepass),
        PassEntry::new(PassSlot::ShadowCasters(1)),
        PassEntry::new(PassSlot::Opaque),
    ];
    for (index, entry) in entries.into_iter().enumerate() {
        records.push(entry, DrawRecord::new(index * 10));
    }
    assert_eq!(records.len(), 4);
    let typed: Vec<_> = records.into_typed::<usize>().collect();
    assert_eq!(
        typed,
        entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| (entry, index * 10))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_draw_with_nothing_to_report_leaves_no_record() {
    let mut records = DrawRecords::default();
    records.push(PassEntry::new(PassSlot::Opaque), DrawRecord::none());
    records.push(PassEntry::new(PassSlot::Opaque), DrawRecord::default());
    assert!(records.is_empty());
    assert_eq!(records.into_typed::<u32>().count(), 0);
}

#[test]
#[should_panic(expected = "returned another type")]
fn a_feature_reads_back_only_its_own_record_type() {
    let mut records = DrawRecords::default();
    records.push(PassEntry::new(PassSlot::Opaque), DrawRecord::new(1_u32));
    let _ = records.into_typed::<u64>().count();
}

/// What the executor's per-entry stamps and records would need of their owner, if they were
/// held by another thread: the record types themselves cross threads.
const _: () = {
    assert_send_sync::<crate::contracts::StockRaster>();
    assert_send_sync::<crate::DrawContext>();
    assert_send_sync::<dyn crate::PreparedFeature>();
};
fn _records_are_send(records: DrawRecords, record: DrawRecord) -> impl Send {
    (records, record)
}
