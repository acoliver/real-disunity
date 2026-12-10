//! Original record attribution for selected admitted raster views.

use worldrunner_render_post::StageId;
use worldrunner_render_post::contracts::{RasterPass, TypedOperation, TypedWork};
use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::offscreen::AdmittedOffscreen;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OriginContext {
    pub(crate) frame: u64,
    pub(crate) ordinals: Vec<usize>,
}

pub(crate) struct RasterSlot {
    pub(crate) stage: &'static str,
    pub(crate) variant: u32,
    pub(crate) occurrence: u32,
    pub(crate) colors: Vec<Option<(String, String, Option<TextureId>)>>,
    pub(crate) resolves: Vec<Option<(String, String, Option<TextureId>)>>,
}

pub(super) fn original_record(
    stage: StageId,
    occurrence: u32,
    ordinals: &[usize],
) -> Option<usize> {
    if stage.level != 0 || !trusted_stage(stage.name) {
        return None;
    }
    ordinals.get(usize::try_from(occurrence).ok()?).copied()
}

fn trusted_stage(stage: &str) -> bool {
    matches!(
        stage,
        "offscreen camera"
            | "offscreen blit"
            | "offscreen copy"
            | "offscreen procedural"
            | "offscreen clear"
            | "offscreen list"
    )
}

fn raster(operation: &TypedOperation) -> Option<&RasterPass> {
    match &operation.work {
        TypedWork::Raster(pass)
        | TypedWork::Draws { pass, .. }
        | TypedWork::Fullscreen { pass, .. } => Some(pass),
        _ => None,
    }
}

pub(crate) fn report_admitted(
    admitted: &AdmittedOffscreen,
    context: &OriginContext,
    candidates: &[(TextureId, wgpu::Texture)],
) {
    for line in report_lines_admitted(admitted, context, candidates) {
        eprintln!("[gpu] {line}");
    }
}

pub(crate) fn report_lines_admitted(
    admitted: &AdmittedOffscreen,
    context: &OriginContext,
    candidates: &[(TextureId, wgpu::Texture)],
) -> Vec<String> {
    let mut slots = Vec::new();
    for entry in admitted.entries() {
        let worldrunner_render_post::AuthoredEntry::Program { operation, .. } = entry else {
            continue;
        };
        let Some(pass) = raster(operation) else {
            continue;
        };
        let mut colors = Vec::new();
        let mut resolves = Vec::new();
        for attachment in &pass.colors {
            colors.push(
                attachment
                    .as_ref()
                    .map(|a| checked_view(&a.view, candidates)),
            );
            resolves.push(
                attachment
                    .as_ref()
                    .and_then(|a| a.resolve.as_ref())
                    .map(|view| checked_view(view, candidates)),
            );
        }
        slots.push(RasterSlot {
            stage: operation.id.stage.name,
            variant: operation.id.stage.level,
            occurrence: operation.id.occurrence,
            colors,
            resolves,
        });
    }
    report_lines(context, slots)
}

fn checked_view(
    view: &worldrunner_render_post::contracts::CheckedView,
    candidates: &[(TextureId, wgpu::Texture)],
) -> (String, String, Option<TextureId>) {
    let mut matching = candidates
        .iter()
        .filter_map(|(id, texture)| (texture == view.view().texture()).then_some(*id));
    let id = matching.next().filter(|_| matching.next().is_none());
    (
        format!("{:?}", view.allocation()),
        format!("{:?}", view.range()),
        id,
    )
}

pub(crate) fn report_lines(
    context: &OriginContext,
    slots: impl IntoIterator<Item = RasterSlot>,
) -> Vec<String> {
    let mut lines = Vec::new();
    for slot in slots {
        let origin = original_record(
            StageId::new(slot.stage, slot.variant),
            slot.occurrence,
            &context.ordinals,
        )
        .map_or_else(
            || "unknown (not proven)".to_owned(),
            |index| index.to_string(),
        );
        for index in 0..slot.colors.len().max(slot.resolves.len()) {
            for (kind, view) in [
                ("color", slot.colors.get(index).cloned().flatten()),
                ("resolve", slot.resolves.get(index).cloned().flatten()),
            ] {
                if kind == "resolve" && view.is_none() {
                    continue;
                }
                let (allocation, subresource, logical_id) = view.map_or_else(
                    || ("unavailable".to_owned(), "unavailable".to_owned(), None),
                    |(allocation, subresource, id)| (allocation, subresource, id),
                );
                let texture = logical_id
                    .map_or_else(|| "unavailable".to_owned(), |id| format!("#{:?}", id.0));
                let trusted = slot.variant == 0
                    && original_record(
                        StageId::new(slot.stage, slot.variant),
                        slot.occurrence,
                        &context.ordinals,
                    )
                    .is_some();
                lines.push(format!("frame {} admitted raster stage={} occurrence={} original-record={origin} source-id-trust={} slot={index} kind={kind} texture={texture} checked-allocation={allocation} subresource={subresource}", context.frame, slot.stage, slot.occurrence, if trusted { "known-stage+occurrence" } else { "untrusted" }));
            }
        }
    }
    lines
}

pub(super) fn report_unavailable(frame: u64, reason: &str) {
    eprintln!(
        "[gpu] frame {frame} indexed color-view report unavailable: {reason}; this does not establish that no write occurred"
    );
}

#[cfg(test)]
#[path = "raster_origin_tests.rs"]
mod tests;
