//! What the mapping of a snapshot did, as counts: the records built and left out, what could not
//! be loaded or uploaded, how the cameras drew and what the storage held. Counts and names only.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Debug, Display};

use worldrunner_render_program::unity::offscreen::{
    CameraDraws, CameraPassReport, ListDraws, OffscreenOperations, PartialMipReads, UnmatchedPasses,
};

use super::compute::DispatchTrace;
use super::frame::{RendererSkip, Skip};
use super::stand_ins::{GlobalReads, StandInCounts};
use super::trace::Phases;

/// The uploaded textures and meshes and the render textures given back to make room in the
/// budget.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reclaimed {
    pub textures: usize,
    pub meshes: usize,
    pub targets: usize,
    /// Their bytes, as the budget counted them.
    pub bytes: u64,
    /// Textures and meshes uploaded again after an earlier reclaim gave them back, and their
    /// bytes as the budget counted them when they were given back. A fresh identity, or one
    /// nothing names again, is not counted.
    pub reuploaded_textures: usize,
    pub reuploaded_meshes: usize,
    pub reuploaded_bytes: u64,
    /// The reclaims that waited for the GPU to finish with what they gave back. A reclaim that
    /// takes only what the GPU has already finished is not counted.
    pub waits: usize,
}

impl Reclaimed {
    /// Adds `other`'s counts to these.
    pub fn add(&mut self, other: Self) {
        self.textures += other.textures;
        self.meshes += other.meshes;
        self.targets += other.targets;
        self.bytes += other.bytes;
        self.reuploaded_textures += other.reuploaded_textures;
        self.reuploaded_meshes += other.reuploaded_meshes;
        self.reuploaded_bytes += other.reuploaded_bytes;
        self.waits += other.waits;
    }

    /// The counts as the report's line about storage given back: what went, what came back
    /// again, and how many reclaims waited for the GPU.
    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "given back to make room: {} textures, {} render textures, {} meshes, {} bytes; \
             uploaded again after being given back: {} textures, {} meshes, {} bytes; \
             reclaims that waited for the GPU: {}",
            self.textures,
            self.targets,
            self.meshes,
            self.bytes,
            self.reuploaded_textures,
            self.reuploaded_meshes,
            self.reuploaded_bytes,
            self.waits
        )
    }
}

/// What the mapping did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    #[cfg(test)]
    pub(crate) material_rebuilds: usize,
    /// The renderer slot lists mapped from scratch, not taken from the drain's cache.
    pub(crate) renderer_mappings: usize,
    /// The reused renderers whose slot lists were checked slot by slot against the materials they
    /// map to.
    pub(crate) slot_checks: usize,
    /// The reused renderers that kept their slot lists because the materials and the available
    /// shaders are those of the update before.
    pub(crate) slots_kept: usize,
    /// The renderers of the frame mapped from their views, not reused from the update before.
    /// The `remap_*` counts below split it by why; they sum to it.
    pub(crate) renderer_remaps: usize,
    /// The renderers reused from the update before with at most their placement recomputed.
    pub(crate) renderers_reused: usize,
    /// Remapped because the cache had no entry for the renderer: the first update, a cache
    /// dropped for a changed renderer count, or the renderer was skipped last time.
    pub(crate) remap_new: usize,
    /// Remapped because the view changed apart from its placement.
    pub(crate) remap_view: usize,
    /// Remapped because the mesh the view names resolves to another mesh or none.
    pub(crate) remap_mesh: usize,
    /// Remapped because the material slots map to other materials.
    pub(crate) remap_slots: usize,
    /// Remapped because the textures its blocks name read differently.
    pub(crate) remap_readings: usize,
    /// 1 when a held mapping was dropped because its renderer left the snapshot, and the
    /// renderer counts the cache was kept for and was asked for.
    pub(crate) renderer_cache_dropped: usize,
    pub(crate) renderer_cache_prev: usize,
    pub(crate) renderer_cache_now: usize,
    pub(crate) main_light_picks: usize,
    /// The main-light agreements of the cameras worked out, not taken from the memo.
    pub(crate) agreements: usize,
    /// The per-draw layers of renderers built, not reused from the update before.
    pub(crate) per_draw_builds: usize,
    #[cfg(test)]
    pub(crate) mesh_resolutions: usize,
    /// The renderer entries the frame held that a mapping put another in place of.
    #[cfg(test)]
    pub(crate) renderer_entries_replaced: usize,
    #[cfg(test)]
    pub(crate) global_work: [usize; 2],
    /// The records the world listed.
    pub records: usize,
    /// The `Record::Globals` the frame holds.
    pub globals_records: usize,
    /// The edits of the global state that copied it because a record still shared it.
    pub globals_clones: usize,
    /// The view layers built for draws, lists and procedural draws.
    pub view_layers_built: usize,
    pub(crate) renderer_list_ns: u128,
    pub(crate) retained_lists: usize,
    pub(crate) retained_candidates: usize,
    pub(crate) retained_culls: usize,
    pub(crate) retained_drop_ns: u128,
    pub(crate) renderer_list_calls: usize,
    pub(crate) mesh_list_ns: u128,
    pub(crate) mesh_list_calls: usize,
    pub(crate) adapt_register_ns: u128,
    pub(crate) adapt_setup_ns: u128,
    pub(crate) adapt_records_ns: u128,
    pub(crate) adapt_cull_ns: u128,
    pub(crate) adapt_cull_calls: usize,
    pub(crate) adapt_renderers_ns: u128,
    pub(crate) adapt_finish_ns: u128,
    /// The records of the frame, after a blit of every pass became one for each pass.
    pub built: usize,
    /// The dispatches among the records. They are not frame records; see [`Placed`].
    pub dispatches: usize,
    /// The record and what it is, for each `--read-target` the frame was asked for.
    pub reads: Vec<(usize, String)>,
    /// Frame-qualified source record mapping used only by selected target reads.
    pub(crate) raster_origin: Option<super::raster_origin::OriginContext>,
    pub skipped: BTreeMap<Skip, usize>,
    pub renderers_skipped: BTreeMap<RendererSkip, usize>,
    /// The `GraphicsFormat` codes of the render textures the frame uses.
    pub formats: BTreeSet<u32>,
    /// What could not be loaded, uploaded or built, by the kind of thing and the name of the
    /// error, such as `shader:NoVulkanPlatform`.
    pub failures: BTreeMap<String, usize>,
    /// The same failures by the chain of variant names inside the error, such as
    /// `texture:Program/Layout/UnsupportedParameter`, and the first message of each chain.
    pub causes: BTreeMap<String, usize>,
    pub examples: BTreeMap<String, String>,
    /// What a built frame did that is worth reading and is not a failure, by name, such as
    /// `draw:SampledWrittenLevelsOnly`, the draws that bound only the levels a texture had written.
    pub notes: BTreeMap<String, usize>,
    /// How each dispatch was bound and what came of it, in call order.
    pub traces: Vec<DispatchTrace>,
    /// What each camera render recorded and left out.
    pub camera_draws: Vec<CameraDraws>,
    /// How each of those camera renders drew, in the same order.
    pub camera_passes: Vec<CameraPassReport>,
    /// The camera draws left out for want of a pass, and the texture reads that bound only the
    /// levels written with the base level, each counted by the tags of the pass concerned.
    pub unmatched_passes: Vec<UnmatchedPasses>,
    pub partial_reads: Vec<PartialMipReads>,
    /// The camera draws left out because no layer names a texture the pass samples, by the
    /// texture property.
    pub missing_textures: BTreeMap<String, usize>,
    /// The draws left out because no layer names a structured buffer the pass reads, by the
    /// buffer property.
    pub missing_buffers: BTreeMap<String, usize>,
    /// The camera draws left out because the mesh lacks a vertex channel the pass reads, by
    /// `channel C for input I`.
    pub missing_channels: BTreeMap<String, usize>,
    /// The camera draws that read a constant for a vertex channel their mesh lacks, by
    /// `channel C for input I as FORMAT`. These draws are recorded; they are not failures.
    pub defaulted_channels: BTreeMap<String, usize>,
    /// The texture properties that named no texture the frame can read and read no stand-in, by
    /// `name: reason`. A property that reads a stand-in is counted in `stand_ins`.
    pub unresolved_textures: BTreeMap<String, usize>,
    /// The draws that read a stand-in texture, by property and reason.
    pub stand_ins: StandInCounts,
    /// The names of the constant buffer members and fixed-state properties that no layer set for
    /// a draw the frame built, camera draws and renderer-list draws alike. The draw keeps the
    /// packer's value, zero, or the pass's own state. The names are not counted per draw.
    pub unset_constants: BTreeSet<String>,
    /// Where building the frame spent its time.
    pub phases: Phases,
    /// The records of the world's list the adapter ran or built, by the kind of work. A command
    /// that sets the running state counts as one and builds none of the frame's records.
    pub built_by_kind: BTreeMap<String, usize>,
    /// The records it left out, by `kind: reason`.
    pub skipped_by_kind: BTreeMap<String, usize>,
    /// The textures the world's globals hold when the frame is mapped, by `name: kind`.
    pub global_textures: BTreeMap<String, usize>,
    /// The texture globals the frame set and the texture names its draws looked up in a slot.
    pub global_reads: GlobalReads,
    /// What the runtime's storage held when the budget first refused an allocation of this work,
    /// as lines; empty when it refused none.
    pub holdings: Vec<String>,
    /// What was given back to make room for this work.
    pub reclaimed: Reclaimed,
    /// Counts that describe what was mapped and are not failures, by description: the formats of
    /// the textures stored, the constants the adapter filled, and so on.
    pub census: BTreeMap<String, usize>,
    /// The pixel reads answered.
    pub pixel_reads: usize,
    /// The pixel reads left unanswered, by the reason.
    pub pixel_reads_refused: BTreeMap<String, usize>,
    /// What the culling records and renderer lists did.
    pub lists: ListReport,
    /// What each draw list recorded and left out, in call order.
    pub list_draws: Vec<ListDraws>,
}

impl ListReport {
    /// Accumulates the named counts without building a frame-local list of names.
    pub(crate) fn accumulate_named(&self, totals: &mut BTreeMap<String, usize>) {
        for (name, count) in [
            ("culling records", self.culls),
            ("renderers kept by culling", self.kept),
            ("renderers culled by planes", self.out_by_planes),
            ("lists made", self.created),
            ("drawing lists drawn", self.drawn),
            ("shadow lists drawn", self.shadow_drawn),
            (
                "shadow casters outside the camera's view",
                self.shadow_outside_view,
            ),
            ("lists with nothing to draw", self.empty),
        ] {
            if let Some(total) = totals.get_mut(name) {
                *total += count;
            } else {
                totals.insert(name.to_owned(), count);
            }
        }
        for (tag, count) in &self.draws_by_tag {
            *totals
                .entry(format!("planned draws with pass tag {tag}"))
                .or_default() += count;
        }
        for (reason, count) in &self.left_out {
            *totals.entry(format!("left out: {reason}")).or_default() += count;
        }
    }
}

/// What the culling records and renderer lists of a frame did, as counts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListReport {
    /// The culling records, the renderers they kept (summed) and those they left out by the view
    /// volume's planes. The layer mask is applied by the world when it makes the record's set, so
    /// the adapter has no renderer of another layer to count.
    pub culls: usize,
    pub kept: usize,
    pub out_by_planes: usize,
    /// The lists made, the drawing lists and the shadow lists drawn with something to draw, and
    /// the draws of lists with nothing left to draw.
    pub created: usize,
    pub drawn: usize,
    pub shadow_drawn: usize,
    /// The renderers the camera's planes dropped that a shadow list casts from, counted for each
    /// list.
    pub shadow_outside_view: usize,
    pub empty: usize,
    /// Renderer-list resolutions reused without rebuilding.
    pub retained_hits: usize,
    /// Renderer-list resolutions rebuilt, by their first mismatch.
    pub retained_misses: RetainedMisses,
    /// The draws the lists planned, by the `LightMode` of the pass they draw (or `override pass
    /// N`).
    pub draws_by_tag: BTreeMap<String, usize>,
    /// The renderers and material slots the lists left out, by the reason. A reason about a
    /// renderer counts the renderer; one about a material counts the slot.
    pub left_out: BTreeMap<String, usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RetainedMiss {
    #[default]
    NoHeldList,
    Context,
    CandidateRevision,
    Usability,
    Materials,
    OverrideMaterial,
    MeshBounds,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetainedMisses {
    pub no_held: usize,
    pub context: usize,
    pub candidate_revision: usize,
    pub usability: usize,
    pub materials: usize,
    pub override_material: usize,
    pub mesh_bounds: usize,
}

impl RetainedMisses {
    #[cfg(test)]
    pub(crate) fn total(&self) -> usize {
        let Self {
            no_held,
            context,
            candidate_revision,
            usability,
            materials,
            override_material,
            mesh_bounds,
        } = self;
        no_held
            + context
            + candidate_revision
            + usability
            + materials
            + override_material
            + mesh_bounds
    }

    pub(crate) fn add(&mut self, reason: RetainedMiss) {
        let count = match reason {
            RetainedMiss::NoHeldList => &mut self.no_held,
            RetainedMiss::Context => &mut self.context,
            RetainedMiss::CandidateRevision => &mut self.candidate_revision,
            RetainedMiss::Usability => &mut self.usability,
            RetainedMiss::Materials => &mut self.materials,
            RetainedMiss::OverrideMaterial => &mut self.override_material,
            RetainedMiss::MeshBounds => &mut self.mesh_bounds,
        };
        *count += 1;
    }

    pub(crate) fn counters(&self, hits: usize) -> String {
        format!(
            "list_hits={} list_miss_no_held={} list_miss_context={} list_miss_candidate_revision={} list_miss_usability={} list_miss_materials={} list_miss_override_material={} list_miss_mesh_bounds={}",
            hits,
            self.no_held,
            self.context,
            self.candidate_revision,
            self.usability,
            self.materials,
            self.override_material,
            self.mesh_bounds,
        )
    }
}

impl Report {
    pub(crate) fn record_retention(&mut self, counts: &super::frame::storage::RetentionCounts) {
        self.retained_lists = counts.lists;
        self.retained_candidates = counts.candidates;
        self.retained_culls = counts.culls;
        self.retained_drop_ns = counts.drop_ns;
    }

    /// Takes what `operations` counted of the draws it holds.
    pub fn absorb_draws(&mut self, operations: &OffscreenOperations) {
        self.camera_draws.extend(operations.camera_draws());
        self.list_draws.extend(operations.list_draws());
        self.camera_passes.extend(operations.camera_passes());
        self.unset_constants
            .extend(operations.missing().iter().cloned());
        for entry in operations.unmatched_passes() {
            self.add_unmatched(entry);
        }
        for entry in operations.partial_mip_reads_by_pass() {
            self.add_partial(entry);
        }
        for entry in operations.missing_texture_draws() {
            *self.missing_textures.entry(entry.texture).or_default() += entry.draws;
        }
        for entry in operations.missing_buffer_draws() {
            *self.missing_buffers.entry(entry.buffer).or_default() += entry.draws;
        }
        self.global_reads
            .read
            .extend(operations.looked_up_textures().iter().cloned());
        self.stand_ins.draws += operations.draws_with_stand_ins();
        for entry in operations.stand_in_draws() {
            let name = format!("{} {}", entry.texture, entry.reason);
            *self.stand_ins.by_property.entry(name).or_default() += entry.draws;
        }
        for entry in operations.missing_channel_draws() {
            let name = format!("channel {} for input {}", entry.channel, entry.input);
            *self.missing_channels.entry(name).or_default() += entry.draws;
        }
        for entry in operations.defaulted_channel_draws() {
            let name = format!(
                "channel {} for input {} as {:?}",
                entry.channel, entry.input, entry.format
            );
            *self.defaulted_channels.entry(name).or_default() += entry.draws;
        }
    }

    fn add_unmatched(&mut self, entry: UnmatchedPasses) {
        let same = |held: &&mut UnmatchedPasses| {
            (&held.key, &held.selected, &held.tags, held.passes)
                == (&entry.key, &entry.selected, &entry.tags, entry.passes)
        };
        if let Some(held) = self.unmatched_passes.iter_mut().find(|held| same(held)) {
            held.draws += entry.draws;
        } else {
            self.unmatched_passes.push(entry);
        }
    }

    fn add_partial(&mut self, entry: PartialMipReads) {
        let same = |held: &&mut PartialMipReads| {
            (
                &held.texture,
                held.written,
                held.total,
                &held.key,
                &held.tag,
            ) == (
                &entry.texture,
                entry.written,
                entry.total,
                &entry.key,
                &entry.tag,
            )
        };
        if let Some(held) = self.partial_reads.iter_mut().find(|held| same(held)) {
            held.reads += entry.reads;
        } else {
            self.partial_reads.push(entry);
        }
    }

    /// Counts a failure of `kind` by the name of `error` and by the chain of names inside it. The
    /// first example of the cause is led by `note` when there is one, such as the shader and pass
    /// of the record that failed.
    pub fn fail(&mut self, kind: &str, note: Option<&str>, error: &(impl Debug + Display)) {
        let name = format!("{kind}:{}", variant_name(error));
        *self.failures.entry(name).or_default() += 1;
        let cause = format!("{kind}:{}", variant_chain(error));
        *self.causes.entry(cause.clone()).or_default() += 1;
        self.examples.entry(cause).or_insert_with(|| match note {
            Some(note) => format!("{note}: {error}"),
            None => error.to_string(),
        });
    }

    /// Counts a failure that has no error behind it, by the whole of its name.
    pub fn count(&mut self, name: &str) {
        self.count_many(name, 1);
    }

    /// Counts `times` failures of the same name. Nothing is counted for zero.
    pub fn count_many(&mut self, name: &str, times: usize) {
        if times > 0 {
            *self.failures.entry(name.to_owned()).or_default() += times;
            *self.causes.entry(name.to_owned()).or_default() += times;
        }
    }

    /// Counts `times` notes of the same name. Nothing is counted for zero.
    pub fn note_many(&mut self, name: &str, times: usize) {
        if times > 0 {
            *self.notes.entry(name.to_owned()).or_default() += times;
        }
    }

    /// Adds the failures, notes, causes and examples of `other` to this report's, keeping the
    /// first example of each cause.
    pub fn absorb_failures(&mut self, other: Self) {
        for (name, count) in other.failures {
            *self.failures.entry(name).or_default() += count;
        }
        for (name, count) in other.notes {
            *self.notes.entry(name).or_default() += count;
        }
        for (cause, count) in other.causes {
            *self.causes.entry(cause).or_default() += count;
        }
        for (cause, example) in other.examples {
            self.examples.entry(cause).or_insert(example);
        }
        for (name, count) in other.unresolved_textures {
            *self.unresolved_textures.entry(name).or_default() += count;
        }
        for (name, count) in other.census {
            *self.census.entry(name).or_default() += count;
        }
        if self.holdings.is_empty() {
            self.holdings = other.holdings;
        }
        self.reclaimed.add(other.reclaimed);
        self.camera_draws.extend(other.camera_draws);
        self.list_draws.extend(other.list_draws);
        self.camera_passes.extend(other.camera_passes);
        self.unset_constants.extend(other.unset_constants);
        self.phases.add(&other.phases);
        for (name, count) in other.global_textures {
            *self.global_textures.entry(name).or_default() += count;
        }
        self.global_reads.add(&other.global_reads);
        for entry in other.unmatched_passes {
            self.add_unmatched(entry);
        }
        for entry in other.partial_reads {
            self.add_partial(entry);
        }
        for (name, count) in other.missing_textures {
            *self.missing_textures.entry(name).or_default() += count;
        }
        for (name, count) in other.missing_buffers {
            *self.missing_buffers.entry(name).or_default() += count;
        }
        for (name, count) in other.missing_channels {
            *self.missing_channels.entry(name).or_default() += count;
        }
        for (name, count) in other.defaulted_channels {
            *self.defaulted_channels.entry(name).or_default() += count;
        }
        self.stand_ins.add(&other.stand_ins);
    }
}

/// The leading identifier of an error's `Debug` form: the name of its variant.
fn variant_name(error: &dyn Debug) -> String {
    variant_chain(error)
        .split('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// The names of the variants nested in an error's `Debug` form, outermost first and joined by
/// `/`: `Program(Layout(UnsupportedParameter { kind: ".." }))` is `Program/Layout/UnsupportedParameter`.
/// The chain ends at a variant whose payload is not another variant.
fn variant_chain(error: &dyn Debug) -> String {
    let text = format!("{error:?}");
    let mut names = Vec::new();
    let mut rest = text.as_str();
    loop {
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if end == 0 {
            break;
        }
        names.push(&rest[..end]);
        match rest[end..].strip_prefix('(') {
            Some(inner) => rest = inner,
            None => break,
        }
    }
    names.join("/")
}
