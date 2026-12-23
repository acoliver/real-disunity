//! A draw list that is encoded again unchanged is recorded once into render bundles and replayed.
//!
//! A bundle holds pipelines, bind groups with their dynamic offsets, vertex and index streams and
//! draws. Viewport, scissor and stencil reference are pass state a bundle cannot set, so a list
//! splits into runs where one of them changes, and the pass sets them before each run. Viewport
//! and scissor persist across `execute_bundles`, as they persist across draws.
//!
//! wgpu applies the pass's stencil reference to a pipeline only when the pipeline is set in the
//! pass, never when a bundle sets it. A draw whose pipeline reads or writes the reference is
//! therefore not recorded into a bundle: it is recorded one by one between the runs.
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::admit_memo::Admitted;
use super::encode_stats::{self, Count};
use super::pass_state::PassState;
use super::raster::DrawsLivePass;
use super::{CheckedDraw, RasterPass, TypedOperation};

/// The attachments a bundle can be executed against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BundleTarget {
    pub colors: Vec<Option<wgpu::TextureFormat>>,
    pub depth: Option<wgpu::RenderBundleDepthStencil>,
    pub samples: u32,
}

/// Pass state a run sets before it executes; `None` keeps what the pass holds.
struct Run {
    draws: Range<usize>,
    changes: Changes,
    bundle: wgpu::RenderBundle,
}

enum Segment {
    Bundle(Run),
    /// Draws recorded one by one, which set their own pass state.
    Direct(Range<usize>),
}

struct Recorded {
    target: BundleTarget,
    draws: Vec<CheckedDraw>,
    segments: Vec<Segment>,
}

/// The encode that did not match the recording, kept to see whether the next one repeats it.
struct Unmatched {
    target: BundleTarget,
    draws: Vec<CheckedDraw>,
}

#[derive(Default)]
struct Held {
    recorded: Option<Arc<Recorded>>,
    unmatched: Option<Unmatched>,
}

#[derive(Default)]
struct State {
    encoded: AtomicBool,
    admissions: AtomicBool,
    held: Mutex<Held>,
    admitted: Mutex<Option<Arc<Admitted>>>,
}

/// Shared by every clone of an operation, so a list replayed from the same entry keeps its
/// bundles. An owner that authors an operation again each update may hand the new operation the
/// recording of the last one: the memo and the bundles are compared with the draws they were
/// made for, so a changed operation is checked in full and never replays another's bundle. A
/// list that starts each update with an empty recording is encoded once, so it never pays for
/// a bundle. Draws that changed are recorded again once two encodes in a row repeat them, so a
/// list that flickers between encodes never rebuilds its bundles.
#[derive(Clone, Default)]
pub struct DrawRecording(Arc<State>);

impl std::fmt::Debug for DrawRecording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrawRecording")
            .field(
                "recorded",
                &self.0.held.lock().is_ok_and(|held| held.recorded.is_some()),
            )
            .finish()
    }
}

/// The bundles to execute for one encode.
pub(super) struct Replay(Arc<Recorded>);

impl DrawRecording {
    #[cfg(test)]
    pub(super) fn admitted_lock_probe(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let state = Arc::downgrade(&self.0);
        move || {
            state
                .upgrade()
                .is_some_and(|state| state.admitted.try_lock().is_ok())
        }
    }

    /// Keep the exact matching snapshot alive even if another admission replaces it.
    pub(super) fn matching_admission(
        &self,
        device: &wgpu::Device,
        operation: &TypedOperation,
    ) -> Option<Arc<Admitted>> {
        // A recording that was never admitted holds no snapshot. Its lock is left alone because
        // the first lock of a macOS mutex allocates, once for every new operation.
        if !self.0.admissions.load(Ordering::Relaxed) {
            encode_stats::add(Count::DrawsFresh, 1);
            return None;
        }
        let snapshot = self.0.admitted.lock().ok().and_then(|slot| slot.clone());
        let reason = match snapshot {
            Some(admitted) if admitted.admits(device, operation) => return Some(admitted),
            Some(_) => Count::DrawsChanged,
            None => Count::DrawsUnremembered,
        };
        encode_stats::add(reason, 1);
        None
    }

    /// Remembers what `operation` was admitted against. The first admission only notes that the
    /// recording was admitted, so an operation authored again each update, which is admitted
    /// once, never pays for a copy.
    pub(super) fn admit(&self, device: &wgpu::Device, operation: &TypedOperation) {
        if !self.0.admissions.swap(true, Ordering::Relaxed) {
            return;
        }
        let admitted = Admitted::of(device, operation).map(Arc::new);
        let previous = if let Ok(mut slot) = self.0.admitted.lock() {
            std::mem::replace(&mut *slot, admitted)
        } else {
            None
        };
        drop(previous);
    }

    /// The bundles that stand for `draws` when they were encoded before, recorded now if this is
    /// the second encode, or the second identical encode since the draws last changed. `None`
    /// means the draws are recorded one by one: this is the first encode, the draws are not the
    /// ones recorded and have not repeated, or there are none.
    pub(super) fn replay(
        &self,
        device: &wgpu::Device,
        pass: &RasterPass,
        draws: &[CheckedDraw],
    ) -> Option<Replay> {
        let first = !self.0.encoded.swap(true, Ordering::Relaxed);
        if draws.is_empty() {
            return None;
        }
        let target = BundleTarget::of(pass, draws);
        let mut held = self.0.held.lock().ok()?;
        match &held.recorded {
            Some(recorded) if recorded.matches(&target, draws) => {
                let recorded = recorded.clone();
                held.unmatched = None;
                return Some(Replay(recorded));
            }
            Some(_)
                if !held
                    .unmatched
                    .as_ref()
                    .is_some_and(|last| last.matches(&target, draws)) =>
            {
                held.unmatched = Some(Unmatched {
                    target,
                    draws: draws.to_vec(),
                });
                return None;
            }
            None if first => return None,
            _ => {}
        }
        let recorded = Arc::new(Recorded::build(device, target, draws));
        held.recorded = Some(recorded.clone());
        held.unmatched = None;
        Some(Replay(recorded))
    }
}

impl Replay {
    /// Issues every draw of the list in order. `issued` runs after each draw is issued; a
    /// bundled draw is also reported to the test-support trace here, as a draw recorded one by
    /// one reports itself.
    pub(super) fn execute(
        &self,
        render: &mut DrawsLivePass<'_, '_, '_>,
        mut issued: impl FnMut(&CheckedDraw, &mut DrawsLivePass<'_, '_, '_>),
    ) {
        for segment in &self.0.segments {
            match segment {
                Segment::Direct(range) => {
                    for draw in &self.0.draws[range.clone()] {
                        draw.encode_witnessed(render);
                        issued(draw, render);
                    }
                }
                Segment::Bundle(run) => {
                    encode_stats::add(Count::BundlesExecuted, 1);
                    render.execute_bundle(&run.changes, &run.bundle);
                    for draw in &self.0.draws[run.draws.clone()] {
                        #[cfg(feature = "test-support")]
                        draw.observe_witnessed(render);
                        issued(draw, render);
                    }
                }
            }
        }
    }
}

impl BundleTarget {
    fn of(pass: &RasterPass, draws: &[CheckedDraw]) -> Self {
        Self {
            colors: pass
                .colors
                .iter()
                .map(|color| color.as_ref().map(|color| color.view.format()))
                .collect(),
            depth: pass
                .depth
                .as_ref()
                .map(super::raster::DepthAttachment::bundle_state),
            samples: draws[0].samples(),
        }
    }
}

impl Recorded {
    fn build(device: &wgpu::Device, target: BundleTarget, draws: &[CheckedDraw]) -> Self {
        let mut segments = Vec::new();
        let mut current = Changes::default();
        // The open segment: where it starts, whether it is a bundle, and what it sets first.
        let mut start = 0;
        let mut bundled = false;
        let mut first = Changes::default();
        for (index, draw) in draws.iter().enumerate() {
            let direct = draw.needs_stencil_reference();
            let change = current.changed_by(draw);
            let splits =
                index > start && (bundled == direct || (bundled && change != Changes::default()));
            if splits {
                segments.push(close(device, &target, draws, start..index, bundled, first));
                start = index;
            }
            if index == start {
                bundled = !direct;
                first = change;
            }
            current.merge(change);
        }
        segments.push(close(
            device,
            &target,
            draws,
            start..draws.len(),
            bundled,
            first,
        ));
        Self {
            target,
            draws: draws.to_vec(),
            segments,
        }
    }

    fn matches(&self, target: &BundleTarget, draws: &[CheckedDraw]) -> bool {
        same_draws(&self.target, &self.draws, target, draws)
    }
}

impl Unmatched {
    fn matches(&self, target: &BundleTarget, draws: &[CheckedDraw]) -> bool {
        same_draws(&self.target, &self.draws, target, draws)
    }
}

fn same_draws(
    target: &BundleTarget,
    draws: &[CheckedDraw],
    other_target: &BundleTarget,
    other: &[CheckedDraw],
) -> bool {
    target == other_target
        && draws.len() == other.len()
        && draws.iter().zip(other).all(|(a, b)| a.same_packet(b))
}

fn close(
    device: &wgpu::Device,
    target: &BundleTarget,
    draws: &[CheckedDraw],
    range: Range<usize>,
    bundled: bool,
    changes: Changes,
) -> Segment {
    if bundled {
        Segment::Bundle(record(device, target, draws, range, changes))
    } else {
        Segment::Direct(range)
    }
}

/// What a draw sets in the pass, as a difference from what the pass holds.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Changes {
    stencil_reference: Option<u32>,
    viewport: Option<[f32; 4]>,
    scissor: Option<[u32; 4]>,
}

impl Changes {
    fn changed_by(&self, draw: &CheckedDraw) -> Self {
        let (stencil_reference, viewport, scissor) = draw.pass_state();
        Self {
            stencil_reference: stencil_reference
                .filter(|value| self.stencil_reference != Some(*value)),
            viewport: viewport.filter(|value| self.viewport != Some(*value)),
            scissor: scissor.filter(|value| self.scissor != Some(*value)),
        }
    }

    pub(super) fn set(&self, pass: &mut wgpu::RenderPass<'_>, state: &mut PassState) {
        if let Some(reference) = self.stencil_reference {
            state.set_stencil_reference(pass, reference);
        }
        if let Some(rect) = self.viewport {
            state.set_viewport(pass, rect);
        }
        if let Some(rect) = self.scissor {
            state.set_scissor(pass, rect);
        }
    }

    fn merge(&mut self, change: Self) {
        self.stencil_reference = change.stencil_reference.or(self.stencil_reference);
        self.viewport = change.viewport.or(self.viewport);
        self.scissor = change.scissor.or(self.scissor);
    }
}

fn record(
    device: &wgpu::Device,
    target: &BundleTarget,
    draws: &[CheckedDraw],
    range: Range<usize>,
    changes: Changes,
) -> Run {
    let mut encoder = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
        label: Some("replayed draws"),
        color_formats: &target.colors,
        depth_stencil: target.depth,
        sample_count: target.samples,
        multiview: None,
    });
    for draw in &draws[range.clone()] {
        draw.encode_bundle(&mut encoder);
    }
    encode_stats::add(Count::BundlesBuilt, 1);
    Run {
        draws: range,
        changes,
        bundle: encoder.finish(&wgpu::RenderBundleDescriptor {
            label: Some("replayed draws"),
        }),
    }
}
