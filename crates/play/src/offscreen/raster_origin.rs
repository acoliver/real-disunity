//! Original record attribution for selected admitted raster views.

mod packet;

use worldrunner_render_post::StageId;
use worldrunner_render_post::contracts::{AllocationKey, RasterPass, TypedOperation, TypedWork};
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
    external: Option<&[AllocationKey]>,
) {
    for line in report_lines_admitted(admitted, context, candidates)
        .into_iter()
        .chain(packet::lines(context.frame, admitted.imports(), external))
    {
        eprintln!("[gpu] {line}");
    }
}

pub(crate) fn report_lines_admitted(
    admitted: &AdmittedOffscreen,
    context: &OriginContext,
    candidates: &[(TextureId, wgpu::Texture)],
) -> Vec<String> {
    let mut slots = Vec::new();
    let mut details = Vec::new();
    for entry in admitted.entries() {
        let worldrunner_render_post::AuthoredEntry::Program { operation, .. } = entry else {
            continue;
        };
        let Some(pass) = raster(operation) else {
            continue;
        };
        let row = Row {
            context,
            stage: operation.id.stage,
            occurrence: operation.id.occurrence,
        };
        push_attachment_details(&mut details, &row, pass);
        push_work_details(&mut details, &row, &operation.work);
        slots.push(raster_slot(&row, pass, candidates));
    }
    let mut lines = report_lines(context, slots);
    lines.extend(details);
    lines
}

fn push_attachment_details(details: &mut Vec<String>, row: &Row<'_>, pass: &RasterPass) {
    for (slot, attachment) in pass.colors.iter().enumerate() {
        if let Some(attachment) = attachment {
            details.push(row.attachment(
                slot,
                attachment.load,
                attachment.store,
                attachment.resolve.is_some(),
            ));
        }
    }
}

fn push_work_details(details: &mut Vec<String>, row: &Row<'_>, work: &TypedWork) {
    match work {
        TypedWork::Draws { draws, .. } => {
            for (index, draw) in draws.iter().enumerate() {
                let geometry = draw.geometry_ranges();
                for (slot, target) in draw.color_target_states().enumerate() {
                    details.push(row.draw(index, slot, geometry.clone(), target.as_ref()));
                }
            }
        }
        TypedWork::Fullscreen { .. } => details.push(row.fullscreen()),
        _ => {}
    }
}

fn raster_slot(
    row: &Row<'_>,
    pass: &RasterPass,
    candidates: &[(TextureId, wgpu::Texture)],
) -> RasterSlot {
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
    RasterSlot {
        stage: row.stage.name,
        variant: row.stage.level,
        occurrence: row.occurrence,
        colors,
        resolves,
    }
}

/// The operation an admitted raster detail row describes. Every detail row starts with this
/// row's prefix, so it cannot borrow another record's attribution.
struct Row<'a> {
    context: &'a OriginContext,
    stage: StageId,
    occurrence: u32,
}

impl Row<'_> {
    /// The frame, stage, occurrence and the fail-closed origin attribution.
    fn prefix(&self) -> String {
        let record = original_record(self.stage, self.occurrence, &self.context.ordinals);
        let origin = record.map_or_else(
            || "unknown (not proven)".to_owned(),
            |index| index.to_string(),
        );
        format!(
            "frame {} admitted raster stage={} occurrence={} original-record={origin} source-id-trust={}",
            self.context.frame,
            self.stage.name,
            self.occurrence,
            if record.is_some() {
                "known-stage+occurrence"
            } else {
                "untrusted"
            }
        )
    }

    fn attachment(
        &self,
        slot: usize,
        load: worldrunner_render_post::AttachmentLoad,
        store: wgpu::StoreOp,
        has_resolve: bool,
    ) -> String {
        format!(
            "{} kind=attachment slot={slot} load={load:?} store={store:?} resolve={}",
            self.prefix(),
            if has_resolve { "present" } else { "none" },
        )
    }

    /// One checked draw's slot detail. An absent target state leaves eligibility unresolved, so
    /// it prints unavailable rather than false; only a checked empty mask or empty range is
    /// ineligible.
    fn draw(
        &self,
        draw: usize,
        slot: usize,
        geometry: (bool, std::ops::Range<u32>, std::ops::Range<u32>),
        target: Option<&(wgpu::ColorWrites, Option<wgpu::BlendState>)>,
    ) -> String {
        let (indexed, elements, instances) = geometry;
        let (eligible, write_state): (String, String) = match target {
            None => (
                "unavailable".to_owned(),
                "write-mask=unavailable blend=unavailable".to_owned(),
            ),
            Some((mask, blend)) => (
                (!mask.is_empty()
                    && elements.start < elements.end
                    && instances.start < instances.end)
                    .to_string(),
                format!(
                    "write-mask={} blend={}",
                    color_mask(*mask),
                    blend.map_or_else(
                        || "disabled".to_owned(),
                        |blend| format!("explicit {blend:?}")
                    ),
                ),
            ),
        };
        format!(
            "{} kind=draw draw={draw} slot={slot} geometry={} elements={elements:?} instances={instances:?} write-eligible={eligible} {write_state}",
            self.prefix(),
            if indexed { "indexed" } else { "generated" },
        )
    }

    fn fullscreen(&self) -> String {
        format!(
            "{} kind=fullscreen draw=unavailable geometry=unavailable write-mask=unavailable blend=unavailable",
            self.prefix(),
        )
    }
}

fn color_mask(mask: wgpu::ColorWrites) -> String {
    let channels = [
        (wgpu::ColorWrites::RED, "RED"),
        (wgpu::ColorWrites::GREEN, "GREEN"),
        (wgpu::ColorWrites::BLUE, "BLUE"),
        (wgpu::ColorWrites::ALPHA, "ALPHA"),
    ];
    let names: Vec<_> = channels
        .into_iter()
        .filter_map(|(channel, name)| mask.contains(channel).then_some(name))
        .collect();
    if names.is_empty() {
        "empty".to_owned()
    } else {
        names.join("|")
    }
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
                let (allocation, subresource, logical_id) = view
                    .unwrap_or_else(|| ("unavailable".to_owned(), "unavailable".to_owned(), None));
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
