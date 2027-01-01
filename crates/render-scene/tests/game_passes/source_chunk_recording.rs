//! A retained recording failure preserves the last successful streamed chunk cache.
use super::fixture::{Rig, SIZE, streamed_terrain_scene};
use super::source_chunk_draws::{self as draws, ChunkSelection, Step};
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::submission::TransactionStatus;
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameConfig, FrameError, FrameFeature,
    PassEntry, PassSlot, PrepareContext, PreparedFeature, entry_observation,
    entry_observation::Recording,
};
use worldrunner_render_scene::compositor::{
    GameBuild, GameFeatureFactory, GamePasses, StockReplacement, TargetDeclaration,
};
use worldrunner_render_scene::test_support::SceneTestSession;
use worldrunner_render_scene::wgpu;

const LATER_NAME: &str = "source.chunk-recording-later";
const LATER_ENTRY: PassEntry = PassEntry::new(PassSlot::Opaque);

fn record_error() -> FrameError {
    FrameError::FeaturePreparation {
        feature: LATER_NAME,
        reason: "retained draw could not record".into(),
    }
}

struct LaterFactory {
    failing: Arc<Mutex<bool>>,
    entries: Arc<Mutex<Vec<PassEntry>>>,
}

impl GameFeatureFactory for LaterFactory {
    fn name(&self) -> &'static str {
        LATER_NAME
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        Vec::new()
    }

    fn replaces_stock(&self) -> StockReplacement {
        StockReplacement::NONE
    }

    fn build(&self, _: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(LaterFeature {
            failing: self.failing.clone(),
            entries: self.entries.clone(),
        }))
    }
}

struct LaterFeature {
    failing: Arc<Mutex<bool>>,
    entries: Arc<Mutex<Vec<PassEntry>>>,
}

impl FrameFeature for LaterFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: vec![worldrunner_render_post::FeaturePass::new(
                LATER_ENTRY.slot(),
            )],
            effects: Vec::new(),
        }
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(LaterPrepared {
            failing: self.failing.clone(),
            entries: self.entries.clone(),
        }))
    }
}

struct LaterPrepared {
    failing: Arc<Mutex<bool>>,
    entries: Arc<Mutex<Vec<PassEntry>>>,
}

impl PreparedFeature for LaterPrepared {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }

    fn draw(
        &self,
        context: &DrawContext,
        _: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        self.entries.lock().unwrap().push(context.entry);
        if *self.failing.lock().unwrap() {
            worldrunner_render_post::DrawRecord::failed(record_error())
        } else {
            worldrunner_render_post::DrawRecord::none()
        }
    }
}

fn steps() -> Vec<Step> {
    let full = Step {
        blue: false,
        chunks: ChunkSelection::Full,
        wrong_import: false,
        front_face: draws::CCW,
    };
    vec![
        full,
        Step {
            chunks: ChunkSelection::One,
            ..full
        },
        full,
    ]
}

fn assert_entry_order(observation: &entry_observation::Observation) {
    let order = observation
        .recordings
        .iter()
        .filter_map(|record| match &record.recording {
            Recording::Entry(entry) => Some(*entry),
            _ => None,
        })
        .collect::<Vec<_>>();
    let source = order
        .iter()
        .position(|entry| *entry == draws::ENTRY)
        .unwrap();
    let later = order
        .iter()
        .position(|entry| *entry == LATER_ENTRY)
        .unwrap();
    assert!(
        source < later,
        "source entry records before the failing later entry"
    );
}

fn assert_failed_frame(
    calls: &draws::Shared,
    successful: &[worldrunner_render_scene::compositor::RecordedPass],
) {
    let observed = calls.lock().unwrap();
    assert_eq!(
        observed.recorded.len(),
        1,
        "failed recording never finishes source"
    );
    assert_eq!(observed.recorded, [successful.to_vec()]);
    assert_eq!(observed.transactions.len(), 2);
    assert_eq!(
        observed.transactions[0].status(),
        TransactionStatus::Submitted
    );
    assert_eq!(
        observed.transactions[1].status(),
        TransactionStatus::Submitted
    );
    assert_eq!(
        observed.counts[1].0, 0,
        "failed frame prepares cached subset"
    );
    assert_eq!(observed.prepared_lengths[1], 1);
}

fn assert_recovered(
    calls: &draws::Shared,
    successful: Vec<worldrunner_render_scene::compositor::RecordedPass>,
    count: usize,
) {
    let observed = calls.lock().unwrap();
    assert_eq!(observed.recorded.len(), 2);
    assert_eq!(observed.recorded, [successful.clone(), successful]);
    assert_eq!(observed.transactions.len(), 3);
    assert!(
        observed
            .transactions
            .iter()
            .all(|tx| tx.status() == TransactionStatus::Submitted)
    );
    assert_eq!(observed.lent, [count; 3]);
    assert_eq!(observed.prepared_lengths[2], count);
    assert_eq!(
        observed.counts[2].0, 0,
        "recovery reuses all {count} baseline chunks"
    );
}

#[test]
fn failed_later_recording_preserves_the_last_successful_chunk_cache() {
    let _session = SceneTestSession::acquire();
    let failing = Arc::new(Mutex::new(false));
    let entries = Arc::new(Mutex::new(Vec::new()));
    let factory = Arc::new(draws::Factory {
        calls: draws::Shared::default(),
        steps: steps(),
    });
    let calls = factory.calls.clone();
    let later = Arc::new(LaterFactory {
        failing: failing.clone(),
        entries: entries.clone(),
    });
    let mut rig = Rig::new(&streamed_terrain_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory).with(later);
    });
    rig.settle_terrain();
    let first = rig.render().expect("initial full frame succeeds");
    let first_pixel = Rig::pixel(&first, 32, 24);
    assert!(first_pixel[1] > 200, "full frame is green: {first_pixel:?}");
    let (count, successful) = baseline_record(&calls);
    entries.lock().unwrap().clear();
    *failing.lock().unwrap() = true;
    let mut encoder = rig
        .context
        .submission()
        .begin(rig.context.device())
        .unwrap();
    let mut outcome = None;
    let observation = entry_observation::observe(|| outcome = Some(rig.encode(&mut encoder)));
    assert_eq!(
        outcome.unwrap().expect_err("later draw fails"),
        record_error()
    );
    assert_eq!(*entries.lock().unwrap(), [LATER_ENTRY]);
    assert_entry_order(&observation);
    encoder.finish().submit().unwrap();
    assert_failed_frame(&calls, &successful);
    *failing.lock().unwrap() = false;
    let third = rig.render().expect("next valid full frame succeeds");
    assert_eq!(Rig::pixel(&third, 32, 24), first_pixel);
    assert_recovered(&calls, successful, count);
}

fn baseline_record(
    calls: &draws::Shared,
) -> (
    usize,
    Vec<worldrunner_render_scene::compositor::RecordedPass>,
) {
    let observed = calls.lock().unwrap();
    let count = observed.lent[0];
    assert!(count >= 2, "fixture lends several chunks");
    assert_eq!(observed.prepared_lengths[0], count);
    assert_eq!(observed.counts[0].0, count as u64);
    assert_eq!(observed.recorded.len(), 1);
    let expected = vec![worldrunner_render_scene::compositor::RecordedPass {
        entry: draws::ENTRY,
        draws: count,
    }];
    assert_eq!(observed.recorded[0], expected);
    (count, expected)
}
