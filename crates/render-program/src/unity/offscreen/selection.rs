//! Retained selections contain only CPU descriptions and resource names/handles. Applying one
//! still imports resources, checks their current state and builds new tracker views.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use crate::ids::{CameraId, MaterialId, MeshId, RendererId, ShaderId, TextureId};
use crate::properties::{PropertyValue, same_reading};
use crate::resources::{BufferHandle, TextureHandle};
use crate::unity::shader::PassSelector;
use crate::unity::state::RenderState;

use super::frame::{Attachment, OffscreenFrame, Record};
use super::keywords::KeywordSetId;
use super::list_steps::AttachmentViews;
use super::packed_blocks::PackedBlocks;
use super::plan::{DrawSpec, ProgramEntry, Services};
use super::selection_inputs::InputStamp;
use super::storage_buffers::StorageInput;
use super::texture_binding::ChosenTexture;
use super::textures::TextureTable;
use super::vertices::GeometryDescription;

/// Attachment recipes depend on storage and its descriptor, both covered by the handles.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct AttachmentRevision {
    color: Option<TextureHandle>,
    depth: Option<TextureHandle>,
}

impl AttachmentRevision {
    fn read(textures: &TextureTable, id: TextureId) -> Option<Self> {
        let info = textures.get(id).ok()?;
        Some(Self {
            color: info.color,
            depth: info.depth,
        })
    }
}

/// Sampled recipes also depend on the texture's sampler generation.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) struct TextureRevision {
    allocation: AttachmentRevision,
    generation: Option<u64>,
}

impl TextureRevision {
    pub(super) fn read(textures: &TextureTable, id: TextureId) -> Option<Self> {
        let info = textures.get(id).ok()?;
        Some(Self {
            allocation: AttachmentRevision {
                color: info.color,
                depth: info.depth,
            },
            generation: info.spec.as_ref().map(|spec| spec.generation),
        })
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) enum DrawSource {
    Renderer(MaterialId, RendererId, usize, MeshId),
    Blit(MaterialId, MeshId),
    Generated(MaterialId, wgpu::PrimitiveTopology, u32, u32),
}

impl DrawSource {
    pub(super) fn mesh(self) -> Option<MeshId> {
        match self {
            Self::Renderer(_, _, _, mesh) | Self::Blit(_, mesh) => Some(mesh),
            Self::Generated(..) => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum RecordKind {
    Camera(CameraId, Option<(u32, wgpu::FrontFace)>),
    List(wgpu::FrontFace),
    Generated(wgpu::FrontFace),
    Blit,
    Clear,
    Other,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct RecordKey {
    kind: RecordKind,
    /// Color order, then depth. Keep the depth separate from the color list.
    colors: Vec<(Attachment, Option<AttachmentRevision>)>,
    depth: Option<(Attachment, Option<AttachmentRevision>)>,
    source: Option<(TextureId, Option<TextureRevision>)>,
}

impl RecordKey {
    pub(super) fn read(textures: &TextureTable, frame: &OffscreenFrame, record: &Record) -> Self {
        let mut key = Self {
            kind: RecordKind::Other,
            colors: Vec::new(),
            depth: None,
            source: None,
        };
        let revision = |a: Attachment| (a, AttachmentRevision::read(textures, a.texture));
        let whole = |texture| revision(Attachment { texture, mip: 0 });
        match record {
            Record::CameraRender { camera, target } => {
                let desc = frame
                    .cameras
                    .get(camera)
                    .map(|c| (c.culling_mask, c.front_face));
                key.kind = RecordKind::Camera(*camera, desc);
                key.colors.push(whole(*target));
            }
            Record::Blit { source, target, .. } => {
                key.kind = RecordKind::Blit;
                key.colors.push(whole(*target));
                key.source = Some((*source, TextureRevision::read(textures, *source)));
            }
            Record::Draws(list) => {
                key.kind = RecordKind::List(list.front_face);
                key.colors
                    .extend(list.target.colors.iter().copied().map(revision));
                key.depth = list.target.depth.map(revision);
            }
            Record::Procedural(draw) => {
                key.kind = RecordKind::Generated(draw.front_face);
                key.colors
                    .extend(draw.target.colors.iter().copied().map(revision));
                key.depth = draw.target.depth.map(revision);
            }
            Record::Clear { target, .. } => {
                key.kind = RecordKind::Clear;
                key.colors
                    .extend(target.colors.iter().copied().map(revision));
                key.depth = target.depth.map(revision);
            }
            _ => {}
        }
        key
    }
}

#[derive(Default)]
pub(super) struct RetainedPlanning {
    records: Vec<RetainedRecord>,
    record: usize,
}

#[derive(Default)]
struct RetainedRecord {
    key: Option<RecordKey>,
    passes: HashMap<PassSelector, HashMap<DrawSource, DrawOccurrences>>,
    views: Option<Arc<AttachmentViews>>,
}

#[derive(Default)]
pub(super) struct RetainedDraw {
    pub(super) selection: Option<Selection>,
    pub(super) blocks: PackedBlocks,
}

/// Slots are visited in occurrence order for a repeated source/pass. Other sources can change
/// queue position without moving or invalidating these slots.
#[derive(Default)]
struct DrawOccurrences {
    first: Box<RetainedDraw>,
    repeated: Vec<StableDraw>,
    visited: usize,
}

struct StableDraw(Box<RetainedDraw>);

impl DrawOccurrences {
    fn next(&mut self) -> &mut RetainedDraw {
        let index = self.visited;
        self.visited += 1;
        if index == 0 {
            return &mut self.first;
        }
        if index > self.repeated.len() {
            self.repeated.push(StableDraw(Box::default()));
        }
        &mut self.repeated[index - 1].0
    }

    fn clear_selections(&mut self) {
        self.first.selection = None;
        for slot in &mut self.repeated {
            slot.0.selection = None;
        }
    }

    fn finish(&mut self) -> bool {
        let visited = std::mem::take(&mut self.visited);
        self.repeated.truncate(visited.saturating_sub(1));
        visited > 0
    }
}

impl RetainedPlanning {
    pub(super) fn begin_record(&mut self, index: usize, key: RecordKey) {
        if self.records.len() <= index {
            self.records.resize_with(index + 1, RetainedRecord::default);
        }
        self.record = index;
        let record = &mut self.records[index];
        if record.key.as_ref() != Some(&key) {
            for sources in record.passes.values_mut() {
                for draws in sources.values_mut() {
                    draws.clear_selections();
                }
            }
            if !record.key.as_ref().is_some_and(|old| {
                old.kind == key.kind && old.colors == key.colors && old.depth == key.depth
            }) {
                record.views = None;
            }
            record.key = Some(key);
        }
    }

    pub(super) fn attachment_views(&mut self) -> &mut Option<Arc<AttachmentViews>> {
        &mut self.records[self.record].views
    }

    pub(super) fn draw_slot(&mut self, spec: &DrawSpec<'_>) -> &mut RetainedDraw {
        let passes = &mut self.records[self.record].passes;
        if !passes.contains_key(spec.selector) {
            passes.insert(spec.selector.clone(), HashMap::new());
        }
        passes
            .get_mut(spec.selector)
            .expect("current selector")
            .entry(spec.source)
            .or_default()
            .next()
    }

    pub(super) fn finish_record(&mut self) {
        self.records[self.record].passes.retain(|_, sources| {
            sources.retain(|_, slots| slots.finish());
            !sources.is_empty()
        });
    }

    pub(super) fn finish_frame(&mut self, records: usize) {
        self.records.truncate(records);
    }
}

pub(super) struct Selection {
    pub(super) entry: Arc<ProgramEntry>,
    pub(super) state: RenderState,
    pub(super) unset: BTreeSet<String>,
    pub(super) sampler_states: Vec<Option<super::sampling::Sampled>>,
    pub(super) textures: Vec<ChosenTexture>,
    pub(super) storage: Vec<StorageInput>,
    pub(super) geometry: Option<Arc<GeometryDescription>>,
    pub(super) reads_described: bool,
    pub(super) key: SelectionKey,
    /// Names this selection among all the state made, so a retained recipe can tell the selection
    /// it was planned with from one made since.
    pub(super) serial: u64,
    /// Whether this selection has passed full binding application and can replay its retained
    /// state, texture-read descriptions, storage ranges and packed uniform blocks.
    pub(super) applied: bool,
}

pub(super) struct SelectionKey {
    pub(super) program: (ShaderId, usize, u32),
    pub(super) constant_fragment: bool,
    pub(super) source: DrawSource,
    pub(super) mesh: Option<BufferHandle>,
    pub(super) selector: PassSelector,
    pub(super) keywords: KeywordSetId,
    pub(super) inputs: InputStamp,
    pub(super) state_reads: Vec<(String, Option<PropertyValue>)>,
}

impl Selection {
    pub(super) fn matches(
        &self,
        svc: &Services<'_>,
        spec: &DrawSpec<'_>,
        inputs: InputStamp,
    ) -> bool {
        self.matches_identity(svc, spec)
            && (self.key.inputs == inputs || self.reads_match(svc, spec))
    }

    /// Whether the selection is still of this program, source, mesh, selector and keywords,
    /// whatever the layers hold. A retained recipe that proved the layers unchanged needs no more.
    pub(super) fn matches_identity(&self, svc: &Services<'_>, spec: &DrawSpec<'_>) -> bool {
        let key = &self.key;
        key.program.0 == spec.shader
            && key.constant_fragment == svc.constant_fragment
            && key.source == spec.source
            && key.mesh == mesh_revision(svc, spec.source)
            && &key.selector == spec.selector
            && key.keywords == spec.keywords
            // `add_shader` removes the program entry; an old entry can never validate again.
            && svc.programs.get(&key.program).is_some_and(|entry| Arc::ptr_eq(entry, &self.entry))
    }

    /// A layer generation can change without changing this program's effective reads.
    fn reads_match(&self, svc: &Services<'_>, spec: &DrawSpec<'_>) -> bool {
        self.key.state_reads.iter().all(|(name, value)| {
            count_comparison(svc);
            same_reading(spec.layers.value(name), value.as_ref())
        }) && self.resources_match(svc, spec)
    }

    fn resources_match(&self, svc: &Services<'_>, spec: &DrawSpec<'_>) -> bool {
        let slots = self.entry.program.layout().slots();
        self.textures.iter().all(|texture| {
            count_comparison(svc);
            texture.matches(svc, spec, &slots[texture.slot])
        }) && self.storage.iter().all(|buffer| {
            count_comparison(svc);
            buffer.matches(spec, svc.defaults)
        })
    }
}

pub(super) fn mesh_revision(svc: &Services<'_>, source: DrawSource) -> Option<BufferHandle> {
    let mesh = svc.meshes.get(source.mesh()?).ok()?;
    Some(mesh.buffer)
}

fn count_comparison(svc: &Services<'_>) {
    #[cfg(not(feature = "test-support"))]
    let _ = svc;
    #[cfg(feature = "test-support")]
    if let Some(metrics) = svc.metrics {
        let counter = &metrics.selection_read_comparisons;
        counter.set(counter.get() + 1);
    }
}
