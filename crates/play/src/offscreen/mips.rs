//! The mip levels of render textures, which a draw writes at level 0 only.
//!
//! A script fills them in one of two ways, and both become render-program's
//! [`Record::GenerateMips`]. The script's own `GenerateMips` command is mapped where it stands. A
//! render texture whose flag asks for automatic generation and that has more than one level gets
//! the record after the records that write its level 0 (a camera render, a blit or a copy into
//! it, a clear or a draw while it is the target), once for each run of consecutive writes: before
//! the next record that reads it, and at the end of the frame when nothing read it first.
//!
//! What a record reads decides where the generation goes. A copy and a blit with no material read
//! their source alone. A clear and a generation read nothing. Every other record (a camera render,
//! a blit with a material, a draw) reads whatever its materials and globals name, so it follows the
//! generation of every texture written before it, except those it writes itself: the texture stays
//! in its run of writes. A dispatch is placed after the generation of the textures it binds.
//!
//! A texture render-program refuses to generate (3D, depth-only, a format the device does not
//! filter) is left alone and counted once for the frame, so the refusal does not fail the build.

use std::collections::BTreeSet;

use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::unity::offscreen::RENDER_FORMATS;
use worldrunner_render_program::unity::offscreen::frame::{Attachments, Record, RenderDimension};
use worldrunner_render_program::unity::offscreen::producer::ColorOutput;
use worldrunner_world_simulation::graphics::{RenderTextureId, WorldRenderTexture};

use super::frame::{Mapper, Skip, is_scratch_render, render_dimension};
use super::ids;
use super::record_set::RecordSet;
use super::records::select_authored_output;

/// The name a texture the device cannot generate mips for is counted under.
pub(super) const UNSUPPORTED: &str = "rendertexture:MipsUnsupported";

/// The `GraphicsFormat` codes of the 32-bit float formats, which a device filters only with the
/// feature that says so.
const FLOAT32_FORMATS: [u32; 2] = [49, 52];

/// The flagged textures a frame has written and not yet generated, in the order they were first
/// written, and those it has counted as refused.
#[derive(Default)]
pub(super) struct AutoMips {
    pending: Vec<TextureId>,
    refused: BTreeSet<TextureId>,
}

/// What the mips of a flagged texture come to.
enum Verdict {
    Generate,
    /// Render-program refuses them, for the reason given.
    Unsupported(String),
    /// The frame does not make the texture at all (its format is not one it draws into), which
    /// has its own count.
    Unmade,
}

/// What a record reads of the textures that wait for their mips.
enum Reads {
    Nothing,
    Only(TextureId),
    Anything,
}

fn reads_of(record: &Record) -> Reads {
    match record {
        Record::Clear { .. } | Record::GenerateMips { .. } | Record::Globals(_) => Reads::Nothing,
        Record::CopyTexture { source, .. }
        | Record::CopyTextureRegion { source, .. }
        | Record::Blit {
            source,
            material: None,
            ..
        } => Reads::Only(*source),
        Record::Blit { .. }
        | Record::CameraRender { .. }
        | Record::Draws(_)
        | Record::Procedural(_) => Reads::Anything,
    }
}

/// Whether `record` writes texture level 0 of `texture`.
fn writes_texture(record: &Record, texture: TextureId) -> bool {
    match record {
        Record::CameraRender { target, .. } | Record::Blit { target, .. } => *target == texture,
        Record::CopyTexture {
            target, target_mip, ..
        }
        | Record::CopyTextureRegion {
            target, target_mip, ..
        } => *target_mip == 0 && *target == texture,
        Record::Clear { target, .. } => attachments_write(target, texture),
        Record::Draws(list) => attachments_write(&list.target, texture),
        Record::Procedural(draw) => attachments_write(&draw.target, texture),
        Record::GenerateMips { .. } | Record::Globals(_) => false,
    }
}

fn attachments_write(attachments: &Attachments, texture: TextureId) -> bool {
    attachments
        .colors
        .iter()
        .chain(&attachments.depth)
        .any(|attachment| attachment.mip == 0 && attachment.texture == texture)
}

fn note_writes(record: &Record, mut note: impl FnMut(TextureId)) {
    match record {
        Record::CameraRender { target, .. } | Record::Blit { target, .. } => note(*target),
        Record::CopyTexture {
            target, target_mip, ..
        }
        | Record::CopyTextureRegion {
            target, target_mip, ..
        } if *target_mip == 0 => note(*target),
        Record::Clear { target, .. } => note_attachments(target, &mut note),
        Record::Draws(list) => note_attachments(&list.target, &mut note),
        Record::Procedural(draw) => note_attachments(&draw.target, &mut note),
        Record::CopyTexture { .. }
        | Record::CopyTextureRegion { .. }
        | Record::GenerateMips { .. }
        | Record::Globals(_) => {}
    }
}

fn note_attachments(attachments: &Attachments, note: &mut impl FnMut(TextureId)) {
    for attachment in attachments
        .colors
        .iter()
        .chain(&attachments.depth)
        .filter(|attachment| attachment.mip == 0)
    {
        note(attachment.texture);
    }
}

impl Mapper<'_> {
    /// The record of the script's own `GenerateMips` command.
    pub(super) fn generate_mips(&self, texture: RenderTextureId) -> Result<RecordSet, Skip> {
        if self.textures.render.get(texture).is_none() {
            return Err(Skip::StaleTarget);
        }
        Ok(RecordSet::One(Record::GenerateMips {
            texture: ids::render_texture(texture),
        }))
    }

    /// Pushes each owned record in order, generating due mips before later reads.
    pub(super) fn with_auto_mips(
        &mut self,
        records: RecordSet,
        selected: Option<(usize, ColorOutput)>,
        single_record: bool,
    ) {
        match records {
            RecordSet::None => {}
            RecordSet::One(record) => self.map_owned(record, selected, single_record),
            RecordSet::Many(records) => {
                for record in records {
                    self.map_owned(record, selected, single_record);
                }
            }
        }
    }

    fn map_owned(
        &mut self,
        record: Record,
        selected: Option<(usize, ColorOutput)>,
        single_record: bool,
    ) {
        match reads_of(&record) {
            Reads::Nothing => {}
            Reads::Only(texture) => {
                let generated = self.take_pending(|held| held == texture);
                self.add_generated(generated);
            }
            Reads::Anything => {
                let generated = self.take_pending(|held| !writes_texture(&record, held));
                self.add_generated(generated);
            }
        }
        if let Record::GenerateMips { texture } = &record {
            self.auto_mips.pending.retain(|held| held != texture);
        }
        note_writes(&record, |texture| self.note_written(texture));
        if let Some((ordinal, output)) = selected
            && single_record
        {
            self.authored_producer = Some(select_authored_output(
                ordinal,
                output,
                self.frame.records.len(),
                &record,
            ));
        }
        self.report.built += usize::from(!is_scratch_render(&record));
        self.frame.records.push(record);
    }

    /// The generation of every flagged texture a dispatch binds that is waiting for it.
    pub(super) fn mips_for_dispatch(&mut self, bound: &BTreeSet<TextureId>) -> Vec<Record> {
        self.take_pending(|held| bound.contains(&held))
    }

    /// The generation of every flagged texture still waiting at the end of the frame.
    pub(super) fn mips_at_end(&mut self) -> Vec<Record> {
        self.take_pending(|_| true)
    }

    /// The generation records of the waiting textures that `due` names, which no longer wait.
    fn take_pending(&mut self, due: impl Fn(TextureId) -> bool) -> Vec<Record> {
        let (now, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.auto_mips.pending)
            .into_iter()
            .partition(|texture| due(*texture));
        self.auto_mips.pending = later;
        if !now.is_empty() {
            *self
                .report
                .census
                .entry("generated mips of flagged render textures".to_owned())
                .or_default() += now.len();
        }
        now.into_iter()
            .map(|texture| Record::GenerateMips { texture })
            .collect()
    }

    /// Notes that the level 0 of `texture` was written, if its flag asks for its mips.
    fn note_written(&mut self, texture: TextureId) {
        if self.auto_mips.pending.contains(&texture) {
            return;
        }
        let Some(desc) = self.described(texture) else {
            return;
        };
        if !desc.auto_generate_mips || desc.mip_count < 2 {
            return;
        }
        match self.verdict(desc) {
            Verdict::Generate => self.auto_mips.pending.push(texture),
            Verdict::Unsupported(reason) => self.refuse(texture, &reason),
            Verdict::Unmade => {}
        }
    }

    /// Whether render-program can generate the mips of `desc`.
    fn verdict(&self, desc: &WorldRenderTexture) -> Verdict {
        if matches!(render_dimension(desc), RenderDimension::D3(_)) {
            return Verdict::Unsupported("3D texture".to_owned());
        }
        if desc.format == 0 {
            return Verdict::Unsupported("depth-only texture".to_owned());
        }
        if !RENDER_FORMATS.contains(&desc.format) {
            return Verdict::Unmade;
        }
        if FLOAT32_FORMATS.contains(&desc.format) && !self.available.float32_filterable {
            return Verdict::Unsupported(format!("format {} is not filtered", desc.format));
        }
        Verdict::Generate
    }

    /// Counts a texture whose mips are left ungenerated, once for the frame.
    fn refuse(&mut self, texture: TextureId, reason: &str) {
        if self.auto_mips.refused.insert(texture) {
            self.report.count(UNSUPPORTED);
            *self
                .report
                .census
                .entry(format!("auto mips left out: {reason}"))
                .or_default() += 1;
        }
    }
}
