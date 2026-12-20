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
use worldrunner_world_simulation::graphics::{RenderTextureId, WorldRenderTexture};

use worldrunner_render_program::unity::offscreen::producer::ColorOutput;

use super::frame::{Mapper, Skip, is_scratch_render, render_dimension};
use super::record_set::RecordSet;
use super::records::select_authored_output;
use super::ids;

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

/// The maximum number of attachments of a record, plus one for the depth.
const MAX_WRITES: usize = 9;

/// The textures whose level 0 `record` writes, in a fixed buffer: colors then depth.
fn writes_of(record: &Record, writes: &mut [Option<TextureId>; MAX_WRITES]) -> usize {
    writes.fill(None);
    let mut count = 0;
    let mut push = |texture: TextureId| {
        if count < MAX_WRITES {
            writes[count] = Some(texture);
            count += 1;
        }
    };
    match record {
        Record::CameraRender { target, .. } | Record::Blit { target, .. } => push(*target),
        Record::CopyTexture {
            target, target_mip, ..
        }
        | Record::CopyTextureRegion {
            target, target_mip, ..
        } => {
            if *target_mip == 0 {
                push(*target);
            }
        }
        Record::Clear { target, .. } => collect_writes(target, &mut push),
        Record::Draws(list) => collect_writes(&list.target, &mut push),
        Record::Procedural(draw) => collect_writes(&draw.target, &mut push),
        Record::GenerateMips { .. } | Record::Globals(_) => {}
    }
    count
}

/// Pushes the level-0 textures of `attachments`, colors then depth.
fn collect_writes(attachments: &Attachments, push: &mut impl FnMut(TextureId)) {
    for attachment in attachments
        .colors
        .iter()
        .chain(&attachments.depth)
        .filter(|attachment| attachment.mip == 0)
    {
        push(attachment.texture);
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

    /// Pushes `records` onto the frame, with, in front of each, the generation of the flagged
    /// textures it must find whole, and the writes of each noted as waiting for theirs.
    pub(super) fn with_auto_mips(
        &mut self,
        records: RecordSet,
        selected: Option<(usize, ColorOutput)>,
        single_record: bool,
    ) {
        if self.auto_mips.pending.is_empty() {
            records.each(|record| self.note_writes(record));
            self.finish_set(records, selected, single_record);
            return;
        }
        let mut mapped = Vec::new();
        records.each(|record| self.map_with_mips(record, &mut mapped));
        let before = self.frame.records.len();
        self.finish_records(mapped);
        if let Some((ordinal, output)) = selected
            && single_record
            && let Some((record, prefix)) = self.frame.records.split_last()
        {
            // Generated mips precede the selected draw; they do not inherit its origin.
            self.authored_producer = Some(select_authored_output(
                ordinal,
                output,
                before + prefix.len(),
                record,
            ));
        }
    }

    /// Notes the level-0 writes of `record` as waiting for their mips.
    fn note_writes(&mut self, record: &Record) {
        let mut writes = [None; MAX_WRITES];
        let count = writes_of(record, &mut writes);
        for texture in writes[..count].iter().flatten().copied() {
            self.note_written(texture);
        }
    }

    /// Pushes `record` onto `mapped`, with the generation due before it.
    fn map_with_mips(&mut self, record: &Record, mapped: &mut Vec<Record>) {
        let mut writes = [None; MAX_WRITES];
        let count = writes_of(record, &mut writes);
        let written: Vec<TextureId> = writes[..count].iter().flatten().copied().collect();
        match reads_of(record) {
            Reads::Nothing => {}
            Reads::Only(texture) => mapped.extend(self.take_pending(|held| held == texture)),
            Reads::Anything => mapped.extend(self.take_pending(|held| !written.contains(&held))),
        }
        if let Record::GenerateMips { texture } = record {
            self.auto_mips.pending.retain(|held| *held != *texture);
        }
        for texture in written {
            self.note_written(texture);
        }
        mapped.push(record.clone());
    }

    /// Pushes `records` onto the frame, keeping the selected draw's origin.
    fn finish_set(
        &mut self,
        records: RecordSet,
        selected: Option<(usize, ColorOutput)>,
        single_record: bool,
    ) {
        if let Some((ordinal, output)) = selected
            && single_record
            && let Some((record, prefix)) = records.split_last()
        {
            self.authored_producer = Some(select_authored_output(
                ordinal,
                output,
                self.frame.records.len() + prefix,
                record,
            ));
        }
        match records {
            RecordSet::None => {}
            RecordSet::One(record) => {
                self.report.built += usize::from(!is_scratch_render(&record));
                self.frame.records.push(record);
            }
            RecordSet::Many(records) => self.finish_records(records),
        }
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
