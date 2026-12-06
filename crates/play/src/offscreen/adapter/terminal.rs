//! The first terminal build and its optional authored-producer diagnostic.

use std::time::Instant;

use worldrunner_render_program::runtime::{ProgramArena, ProgramRuntime};
use worldrunner_render_program::unity::offscreen::producer::{
    AuthoredProducer, ProducerObservation,
};
use worldrunner_render_program::unity::offscreen::{OffscreenOperations, OffscreenState, Refusal};

use super::{Adapted, ids, note_build};
use crate::offscreen::AdaptProducerError;

/// The diagnostic carried with a successful terminal packet that requested a producer.
pub(crate) type ProducerDiagnostic = Result<ProducerObservation, AdaptProducerError>;

/// Built operations and the producer diagnostic, when requested.
pub(crate) struct BuiltOperations {
    pub(crate) operations: OffscreenOperations,
    pub(crate) diagnostic: Option<ProducerDiagnostic>,
}

/// Builds the lowered frame with terminal readback. Refusals are returned directly so callers
/// retain the original error and record attribution; rebuilding would invalidate packet ancestry.
pub(crate) fn build_terminal(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
    selection: Option<Result<AuthoredProducer, AdaptProducerError>>,
) -> Result<BuiltOperations, Refusal> {
    let started = Instant::now();
    let screen = ids::screen_color();
    let (operations, diagnostic) = match selection {
        Some(Ok(producer)) => {
            let (operations, observation) = state.build_with_terminal_producer(
                runtime,
                arena,
                &adapted.frame,
                screen,
                producer,
            )?;
            (operations, Some(Ok(observation)))
        }
        selection => (
            state.build_with_terminal(runtime, arena, &adapted.frame, screen)?,
            selection.and_then(Result::err).map(Err),
        ),
    };
    adapted.report.phases.build += started.elapsed();
    note_build(&mut adapted.report, &operations);
    Ok(BuiltOperations {
        operations,
        diagnostic,
    })
}
