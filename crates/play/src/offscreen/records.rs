//! The walk over a snapshot's work: each command in call order becomes the records it stands for,
//! or is placed (a dispatch, a pixel read) or is counted as left out.

use std::collections::BTreeSet;
use std::sync::Arc;

use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::unity::offscreen::frame::{CameraUiDraw, Record};
use worldrunner_render_program::unity::offscreen::producer::{AuthoredProducer, ColorOutput};
use worldrunner_world_simulation::graphics::{ComputeBindings, OffscreenWork, TextureRef};

use worldrunner_world_simulation::ui::presentation::CanvasCamera;

use super::UiFrame;
use super::frame::{Mapper, Placed, ProducerSelection, Skip, is_scratch_render};
use super::ids;
use super::pixels::{self, Wanted};
use super::script::kind;
use super::ui_authoring::{UiBatch, UiSchedule};
use super::ui_frame::MAIN_TEXTURE;
use super::{AdaptProducerError, RequestedOutput};

/// Pins one exact original work item before classifying what it could write.
fn pin_color(
    (request, host_work_count): ProducerSelection<'_>,
    work: &[OffscreenWork],
) -> Result<(usize, ColorOutput), AdaptProducerError> {
    let ordinal = request.work_ordinal;
    let Some(work) = work
        .get(..host_work_count)
        .and_then(|host| host.get(ordinal))
    else {
        return Err(AdaptProducerError::MissingWork);
    };
    if *work != request.expected_work {
        return Err(AdaptProducerError::WorkMismatch);
    }
    let RequestedOutput::Color(output) = request.output else {
        return Err(AdaptProducerError::UnsupportedResolve);
    };
    if !matches!(work, OffscreenWork::DrawMesh { pass, .. } if *pass >= 0) {
        return Err(AdaptProducerError::NoColorWriter);
    }
    Ok((ordinal, output))
}

fn select_authored_output(
    work_ordinal: usize,
    output: ColorOutput,
    record_index: usize,
    record: &Record,
) -> Result<AuthoredProducer, AdaptProducerError> {
    let Record::Draws(list) = record else {
        return Err(AdaptProducerError::NoColorWriter);
    };
    if list.draws.is_empty() {
        return Err(AdaptProducerError::NoColorWriter);
    }
    let Some(attachment) = list.target.colors.get(output.slot) else {
        return Err(AdaptProducerError::OutputMismatch);
    };
    if attachment.texture != output.texture || attachment.mip != output.mip {
        return Err(AdaptProducerError::OutputMismatch);
    }
    Ok(AuthoredProducer {
        work_ordinal,
        record_index,
        output,
    })
}

impl Mapper<'_> {
    /// Maps every command of the snapshot, then generates the mips of the flagged textures that
    /// are still waiting for them.
    pub(super) fn records(
        &mut self,
        producer: Option<ProducerSelection<'_>>,
        ui: Option<&UiFrame>,
        batch: UiBatch<'_>,
    ) -> Result<(), String> {
        let selected = producer.and_then(|request| match pin_color(request, &self.snapshot.work) {
            Ok(selected) => {
                self.authored_producer = Some(Err(AdaptProducerError::NoColorWriter));
                Some(selected)
            }
            Err(error) => {
                self.authored_producer = Some(Err(error));
                None
            }
        });
        let mut atlas = UiSchedule::new(ui, batch, self)?;
        atlas.before_work(self);
        for (index, work) in self.snapshot.work.iter().enumerate() {
            let selected = selected.filter(|(ordinal, _)| *ordinal == index);
            self.map_work(index, work, selected, None);
            atlas.at(self, index);
        }
        atlas.finish(self, self.snapshot.work.len());
        let generated = self.mips_at_end();
        self.add_generated(generated);
        Ok(())
    }

    pub(super) fn map_work(
        &mut self,
        index: usize,
        work: &OffscreenWork,
        selected: Option<(usize, ColorOutput)>,
        owner: Option<CanvasCamera>,
    ) {
        if let OffscreenWork::Dispatch { bindings, .. } = work {
            self.dispatch(index, bindings);
            return;
        }
        if let Some(wanted) = Wanted::of(work) {
            self.pixel_read(index, wanted);
            return;
        }
        let mut records = match self.record(index, work) {
            Ok(records) => records,
            Err(skip) => {
                self.count_skipped(work, skip);
                return;
            }
        };
        *self
            .report
            .built_by_kind
            .entry(kind(work).to_owned())
            .or_default() += 1;
        if let (Some(owner), OffscreenWork::DrawMesh { block, .. }) = (owner, work) {
            let image = block.as_ref().and_then(|block| {
                block
                    .textures
                    .iter()
                    .find_map(|(name, slot)| match slot.texture {
                        TextureRef::Asset(id) if name == MAIN_TEXTURE => Some(id),
                        _ => None,
                    })
            });
            let ui = CameraUiDraw {
                camera: owner.camera.identity_parts(),
                canvas_layer: owner.layer,
                image,
            };
            for record in &mut records {
                if let Record::Draws(list) = record {
                    Arc::make_mut(list).camera_ui = Some(ui);
                }
            }
        }
        self.append_records(records, selected);
    }

    fn count_skipped(&mut self, work: &OffscreenWork, skip: Skip) {
        *self.report.skipped.entry(skip).or_default() += 1;
        *self
            .report
            .skipped_by_kind
            .entry(format!("{}: {skip:?}", kind(work)))
            .or_default() += 1;
    }

    fn append_records(&mut self, records: Vec<Record>, selected: Option<(usize, ColorOutput)>) {
        if !records.is_empty()
            && let Some(pending) = self.pending_globals()
        {
            self.frame.records.push(pending);
        }
        let single_record = records.len() == 1;
        let records = self.with_auto_mips(records);
        // Generated mips precede the selected draw; they do not inherit its origin.
        if let Some((ordinal, output)) = selected
            && single_record
            && let Some((record, prefix)) = records.split_last()
        {
            self.authored_producer = Some(select_authored_output(
                ordinal,
                output,
                self.frame.records.len() + prefix.len(),
                record,
            ));
        }
        self.finish_records(records);
    }

    fn finish_records(&mut self, records: Vec<Record>) {
        self.report.built += records
            .iter()
            .filter(|record| !is_scratch_render(record))
            .count();
        self.frame.records.extend(records);
    }

    /// Adds records the adapter made of its own, which no command of the world listed.
    pub(super) fn add_generated(&mut self, records: Vec<Record>) {
        self.report.built += records.len();
        self.frame.records.extend(records);
    }

    /// Notes where a dispatch sits and brings the render textures its properties name into the
    /// frame, so they exist when the dispatch binds them. The flagged ones it binds are generated
    /// before it.
    fn dispatch(&mut self, work: usize, bindings: &ComputeBindings) {
        self.report.dispatches += 1;
        let bound: BTreeSet<TextureId> = bindings
            .properties
            .textures
            .iter()
            .filter_map(|(_, slot)| match slot.texture {
                TextureRef::Render(id) => Some(ids::render_texture(id)),
                _ => None,
            })
            .collect();
        let generated = self.mips_for_dispatch(&bound);
        self.add_generated(generated);
        self.placements.push(Placed {
            after: self.frame.records.len(),
            work,
        });
        for (_, slot) in &bindings.properties.textures {
            self.textures.resolve(&slot.texture);
        }
    }

    /// Notes where a pixel read sits and brings its render texture into the frame, so it exists
    /// when the read is made. A texture of integers or one the snapshot lacks is refused here.
    fn pixel_read(&mut self, work: usize, wanted: Wanted) {
        let refusal = match self.snapshot.render_textures.get(&wanted.texture) {
            None => Some(pixels::REFUSED_NO_TEXTURE),
            Some(texture) if pixels::is_integer_format(texture.format) => {
                Some(pixels::REFUSED_INTEGER)
            }
            Some(_) => None,
        };
        if let Some(reason) = refusal {
            *self
                .report
                .pixel_reads_refused
                .entry(reason.to_owned())
                .or_default() += 1;
            return;
        }
        self.textures.resolve(&TextureRef::Render(wanted.texture));
        self.placements.push(Placed {
            after: self.frame.records.len(),
            work,
        });
    }
}
