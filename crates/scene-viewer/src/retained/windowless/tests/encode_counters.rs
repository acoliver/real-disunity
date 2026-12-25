//! A drawn frame reports the encode counts of the render thread as well as main's, once each.

use super::game_screen::{scene, shared};
use super::host;
use crate::cpu_profile::CpuProfile;
use crate::{RetainedDriver, RetainedEvent, RetainedHost, RetainedTick};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use worldrunner_render_post::contracts::{
    EncodeStats, encode_stats::seed as seed_encode_stats, take_encode_stats,
};

/// Seeds far above what the small scene admits, so a frame's own draws cannot be mistaken for them.
const RENDER: [usize; 2] = [1_000_000, 2_000_000];
const MAIN: [usize; 2] = [4_000_000, 8_000_000];
const OWN_WORK: usize = 100_000;

/// Reports main's counts and completes the update when a frame is drawn, as a player's driver does.
#[derive(Default)]
struct Reporting(u64);

impl RetainedDriver for Reporting {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        self.0 += 1;
        CpuProfile::start_update(self.0);
        Ok(())
    }

    fn event(
        &mut self,
        _: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if matches!(
            event,
            RetainedEvent::Presented { .. } | RetainedEvent::RenderedOffscreen { .. }
        ) {
            CpuProfile::encode_counters();
            CpuProfile::complete_update();
        }
        Ok(())
    }
}

fn seed([draws_fresh_checked, draws_packet_reused]: [usize; 2]) {
    seed_encode_stats(EncodeStats {
        draws_fresh_checked,
        draws_packet_reused,
        ..EncodeStats::default()
    });
}

fn count(detail: &str, key: &str) -> usize {
    let mut values = detail
        .split_whitespace()
        .filter_map(|word| word.strip_prefix(key)?.strip_prefix('='));
    let value = values.next().expect(key).parse().unwrap();
    assert!(values.next().is_none(), "{key} repeats in {detail}");
    value
}

#[test]
fn a_drawn_frame_reports_the_render_threads_encode_counts_once() {
    type Updates = Rc<RefCell<Vec<Vec<[usize; 2]>>>>;
    let updates = Updates::default();
    let output = Rc::clone(&updates);
    let _profile = CpuProfile::begin_updates(move |update| {
        output.borrow_mut().push(
            update
                .rows
                .iter()
                .filter(|row| row.stage == "encode_counters")
                .map(|row| {
                    let detail = row.detail.as_deref().unwrap();
                    ["draws_fresh_checked", "draws_packet_reused"].map(|key| count(detail, key))
                })
                .collect(),
        );
    })
    .unwrap();
    CpuProfile::start_updates();
    let (gpu, _device, _authority) = shared();
    let mut driver = Reporting::default();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    take_encode_stats();
    run.with_renderer(|_| {
        take_encode_stats();
        seed(RENDER);
    });
    seed(MAIN);

    let deadline = Instant::now() + Duration::from_mins(1);
    while updates.borrow().len() < 2 {
        run.frame_settled().unwrap();
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "two updates never completed");
        std::thread::yield_now();
    }
    run.shutdown().unwrap();

    let updates = updates.borrow();
    for seeded in [RENDER, MAIN] {
        let holds = |row: &&[usize; 2]| {
            row.iter()
                .zip(seeded)
                .all(|(&value, seed)| (seed..seed + OWN_WORK).contains(&value))
        };
        assert_eq!(
            updates[0].iter().filter(holds).count(),
            1,
            "the first update reports {seeded:?} once: {updates:?}"
        );
    }
    assert!(
        updates[1..]
            .iter()
            .flatten()
            .flatten()
            .all(|&value| value < OWN_WORK),
        "a later update repeats a seeded count: {updates:?}"
    );
}
