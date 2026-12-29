//! The passes a game plans, prepares and finishes in each frame.
use super::compute::GameComputeSpec;
use super::plan::GamePassSpec;
use super::prepared_draw::ReadyDraw;
use super::registry::GameBuild;
use super::targets::GameTargets;
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    BuildContext, DrawContext, DrawRecord, DrawRecords, FeatureDeclaration, FrameError,
    FrameFeature, PassDeclaration, PassEntry, PlanningViews, PrepareContext, PreparedFeature,
    ResourceRef,
};

/// Declares and prepares the game's passes for each frame. `plan` runs before preparation;
/// `prepare` returns draws grouped in the source's declaration order. `finish` runs after this
/// feature's segment records and lists its recorded raster passes in declaration order. The
/// renderer schedules passes by place and occurrence. A depth-prefix source
/// plans passes only after the depth prepass, while its ordinary source handles frame passes.
/// `PrepareContext::publish` is refused inside a capture. A source that needs submission status
/// keeps `context.publications()` and reads its status.
pub trait GamePassSource: Send + 'static {
    /// Declares this frame's passes and prepared resource access. A frame whose depth prefix is
    /// encoded separately plans the prefix source twice: for the prefix and for the frame that
    /// completes it.
    ///
    /// # Errors
    /// The source's own refusal, which leaves the frame without a plan.
    fn plan(&mut self, frame: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError>;
    /// Prepares the draws for the plan made for this frame, grouped by entry in declaration order.
    /// If the source builds a separate list of raster entries, call
    /// [`GameFramePlan::validate_draw_entries`] before preparing resources. Include empty passes
    /// once and keep one entry per pass even when it produces several draws.
    /// The dispatches of a planned compute pass are staged here with
    /// `PrepareContext::record_in_compute_pass`.
    ///
    /// # Errors
    /// The source's own refusal. The frame then records none of its draws.
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError>;
    /// Receives the raster passes this source's segment recorded, in declaration order. Compute
    /// passes are not listed. The renderer schedules passes by place and occurrence.
    ///
    /// The callback runs before submission. Its fresh context has no pass declarations.
    /// Resolve any required target during preparation. For streamed terrain, forward both
    /// arguments unchanged to `GameChunkDraws::finish` on the instance that prepared the list.
    /// An empty list needs no target lookup, but its zero-draw record still identifies the
    /// entry. Only submission of the segment that prepared and recorded it can replace the
    /// previous list. To keep that list while inactive, skip chunk preparation.
    fn finish(&mut self, _context: &mut PrepareContext<'_>, _recorded: &[RecordedPass]) {}
}

/// Read-only declarations already planned before this source's planning callback.
pub struct GamePlanView<'a> {
    declarations: &'a [PassDeclaration],
}

impl GamePlanView<'_> {
    /// The passes declared so far, in source declaration order.
    pub fn passes(&self) -> &[PassDeclaration] {
        self.declarations
    }

    /// Whether the passes declared so far include a depth prepass that writes frame depth.
    /// Returns false while Opaque has not been declared yet.
    pub fn prepass_writes_frame_depth(&self) -> bool {
        super::plan::prepass_writes_frame_depth(self.declarations)
    }
}

/// What a source does in one frame. A plan without passes is valid.
#[derive(Clone, Debug, Default)]
pub struct GameFramePlan {
    /// The passes, in the order this source declares them. `prepare` returns draws grouped in
    /// this order and `finish` lists recorded raster passes in this order. The renderer schedules
    /// them by place and occurrence.
    pub passes: Vec<GamePlannedPass>,
    /// Resources the work staged in `prepare` reads.
    pub prepared_reads: Vec<ResourceRef>,
    /// Resources the work staged in `prepare` writes. Each must be staged in that frame.
    pub prepared_writes: Vec<ResourceRef>,
}

impl GameFramePlan {
    /// Checks one entry per declared raster pass, including passes with no draws.
    /// Call before preparing resources or dispatching work. Both lists use declaration order.
    ///
    /// # Errors
    /// Reports the first mismatched, missing or extra entry by ordinal.
    pub fn validate_draw_entries(
        declared: &[PassEntry],
        actual: &[PassEntry],
    ) -> Result<(), FrameError> {
        for (ordinal, (expected, found)) in declared.iter().zip(actual).enumerate() {
            if expected != found {
                return Err(draw_entry_mismatch(
                    ordinal,
                    expected.to_string(),
                    found.to_string(),
                ));
            }
        }
        if declared.len() > actual.len() {
            return Err(draw_entry_mismatch(
                actual.len(),
                declared[actual.len()].to_string(),
                "missing".to_owned(),
            ));
        }
        if actual.len() > declared.len() {
            return Err(draw_entry_mismatch(
                declared.len(),
                "missing".to_owned(),
                actual[declared.len()].to_string(),
            ));
        }
        Ok(())
    }
}

fn draw_entry_mismatch(ordinal: usize, expected: String, actual: String) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "game pass source",
        reason: format!("draw entry ordinal {ordinal}: expected {expected}, actual {actual}"),
    }
}

/// One planned pass.
#[derive(Clone, Debug, PartialEq)]
pub enum GamePlannedPass {
    /// A raster pass that records the draws `prepare` returns for its entry.
    Draw {
        /// The pass and its attachments.
        spec: GamePassSpec,
        /// Whether `prepare` may return no draw for the entry. The pass then runs with none.
        allow_empty: bool,
    },
    /// A compute pass whose dispatches `prepare` stages.
    Compute(GameComputeSpec),
}

/// A raster pass a segment recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordedPass {
    /// The planned entry.
    pub entry: PassEntry,
    /// How many draws it recorded, zero for an allowed empty pass.
    pub draws: usize,
}

impl GameBuild<'_> {
    /// A frame feature that runs `source`. Its draws must come from this factory's resource store.
    pub fn game_pass_source<S: GamePassSource>(&self, source: S) -> Box<dyn FrameFeature> {
        Box::new(GamePassFeature {
            targets: self.targets.clone(),
            source: Arc::new(Mutex::new(source)),
            planned: Arc::new(Mutex::new(GameFramePlan::default())),
            store: self.resources.id(),
        })
    }
}

struct GamePassFeature<S> {
    targets: GameTargets,
    source: Arc<Mutex<S>>,
    planned: Arc<Mutex<GameFramePlan>>,
    store: u64,
}

impl<S: GamePassSource> FrameFeature for GamePassFeature<S> {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        *self
            .planned
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = GameFramePlan::default();
        let plan = self
            .source
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .plan(&GamePlanView {
                declarations: passes,
            })?;
        self.targets
            .plan_prepared(&plan.prepared_reads, &plan.prepared_writes, views)?;
        let mut declaration = FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        };
        for planned in &plan.passes {
            let feature_pass = match planned {
                GamePlannedPass::Draw { spec, .. } => {
                    self.targets.plan_pass(spec, passes, views)?
                }
                GamePlannedPass::Compute(spec) => {
                    self.targets.plan_compute_pass(spec, passes, views)?
                }
            };
            declaration.passes.push(feature_pass);
        }
        *self
            .planned
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = plan;
        Ok(declaration)
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(GamePassPrepared {
            source: self.source.clone(),
            plan: self.planned.clone(),
            store: self.store,
            ready: Vec::new(),
        }))
    }
}

#[derive(Clone, Copy)]
struct DrawCount(usize);

struct GamePassPrepared<S> {
    source: Arc<Mutex<S>>,
    plan: Arc<Mutex<GameFramePlan>>,
    store: u64,
    ready: Vec<ReadyDraw>,
}

impl<S: GamePassSource> PreparedFeature for GamePassPrepared<S> {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        self.ready.clear();
        let ready = self
            .source
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .prepare(context)?;
        let plan = self
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        validate_ready(
            "game pass source",
            &plan,
            &ready,
            context.frame_id(),
            self.store,
        )?;
        self.ready = ready;
        Ok(())
    }

    fn draw(&self, context: &DrawContext, pass: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        let mut count = DrawCount(0);
        for draw in self
            .ready
            .iter()
            .filter(|draw| draw.entry() == context.entry)
        {
            draw.record(pass);
            count.0 += 1;
        }
        DrawRecord::new(count)
    }

    fn finish_draws(&mut self, context: &mut PrepareContext<'_>, records: DrawRecords) {
        let counts: Vec<_> = records
            .into_typed::<DrawCount>()
            .map(|(entry, draws)| (entry, draws.0))
            .collect();
        let plan = self
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let recorded = plan
            .passes
            .iter()
            .filter_map(|pass| match pass {
                GamePlannedPass::Draw { spec, .. } => counts.iter().find_map(|(entry, draws)| {
                    (*entry == spec.entry()).then_some(RecordedPass {
                        entry: spec.entry(),
                        draws: *draws,
                    })
                }),
                GamePlannedPass::Compute(_) => None,
            })
            .collect::<Vec<_>>();
        self.source
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .finish(context, &recorded);
    }
}

fn validate_ready(
    feature: &'static str,
    plan: &GameFramePlan,
    ready: &[ReadyDraw],
    frame: u64,
    store: u64,
) -> Result<(), FrameError> {
    let expected: Vec<_> = plan
        .passes
        .iter()
        .filter_map(|pass| match pass {
            GamePlannedPass::Draw { spec, allow_empty } => Some((spec.entry(), *allow_empty)),
            GamePlannedPass::Compute(_) => None,
        })
        .collect();
    let mut counts = vec![0; expected.len()];
    let mut current = 0;
    for draw in ready {
        if draw.frame != frame {
            return Err(refusal(
                feature,
                draw.entry(),
                "the draw was prepared for a different frame",
            ));
        }
        if draw.store != store {
            return Err(refusal(
                feature,
                draw.entry(),
                "the draw was prepared by a different resource store",
            ));
        }
        while current < expected.len() && expected[current].0 != draw.entry() {
            current += 1;
        }
        if current == expected.len() {
            return Err(refusal(
                feature,
                draw.entry(),
                "prepared entries differ from planned entries",
            ));
        }
        counts[current] += 1;
    }
    for (index, (entry, allow_empty)) in expected.iter().enumerate() {
        if counts[index] == 0 && !allow_empty {
            return Err(refusal(
                feature,
                *entry,
                "a planned draw pass returned no draws",
            ));
        }
    }
    Ok(())
}

fn refusal(feature: &'static str, entry: PassEntry, reason: &str) -> FrameError {
    FrameError::FeaturePreparation {
        feature,
        reason: format!("pass {entry}: {reason}"),
    }
}

#[cfg(test)]
#[path = "prefix_view_tests.rs"]
mod prefix_view_tests;

#[cfg(test)]
#[path = "preflight_tests.rs"]
mod preflight_tests;
