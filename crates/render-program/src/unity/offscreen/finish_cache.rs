//! Reuse immutable checked resources within one arena; pass uses and uploads stay frame-local.

use rustc_hash::FxHashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use worldrunner_render_gpu::submission::FrameLease;
use worldrunner_render_post::contracts::{
    AllocationKey, BufferBinding, BufferView, CheckedBindings, CheckedDraw, DrawRecording,
    RasterId, ResourceImportKeys, SamplerBinding, Semantic, TextureBinding, TextureBindingKind,
    TextureRange,
};

use crate::packet::PipelineRequest;
use crate::pipeline_key::Key;

use super::build_metrics::BuildKind;
use super::tracker::Tracker;
use super::vertices::PlannedGeometry;

#[derive(Default)]
pub(super) struct FinishCache {
    lease: Option<FrameLease>,
    /// The identities the last build of each kind imported. A retained list names the identities
    /// of its own kind's build, so a build of the other kind must not replace them.
    imports: [ResourceImportKeys; 2],
    /// What each kind's builds checked and admitted. Every build sweeps what it did not use, so
    /// one shared set would lose an ordinary build's checked draws, and with them the identity
    /// the camera operation's admission memo compares, whenever a synchronous build between two
    /// ordinary ones drew something else.
    books: [Book; 2],
    /// The kind of the build in progress, which names its book.
    kind: BuildKind,
}

#[derive(Default)]
struct Book {
    groups: Recent<GroupKey, CheckedBindings>,
    draws: Recent<DrawKey, CheckedDraw>,
    /// What each draw operation was last admitted against, by operation id so an operation
    /// authored again each build finds it. A different operation under that id differs from what
    /// the recording remembers and is validated in full.
    recordings: Recent<RasterId, DrawRecording>,
}

impl FinishCache {
    pub(super) fn begin(&mut self, lease: &FrameLease, kind: BuildKind) -> ResourceImportKeys {
        if !self.lease.as_ref().is_some_and(|old| old.same_owner(lease)) {
            *self = Self {
                lease: Some(lease.clone()),
                ..Self::default()
            };
        }
        self.kind = kind;
        std::mem::take(&mut self.imports[kind.slot()])
    }

    pub(super) fn groups(&mut self) -> &mut Recent<GroupKey, CheckedBindings> {
        &mut self.books[self.kind.slot()].groups
    }

    pub(super) fn draws(&mut self) -> &mut Recent<DrawKey, CheckedDraw> {
        &mut self.books[self.kind.slot()].draws
    }

    /// The recording kept for the draw operation `id` of the build in progress, started on its
    /// first use.
    pub(super) fn recording(&mut self, id: RasterId) -> DrawRecording {
        let recordings = &mut self.books[self.kind.slot()].recordings;
        if let Some(kept) = recordings.get(&id) {
            return kept;
        }
        let started = DrawRecording::default();
        recordings.insert(id, &started);
        started
    }

    pub(super) fn end(&mut self, kind: BuildKind, imports: ResourceImportKeys) {
        let book = &mut self.books[kind.slot()];
        book.groups.sweep();
        book.draws.sweep();
        book.recordings.sweep();
        self.imports[kind.slot()] = imports;
    }
}

pub(super) struct Recent<K, V>(FxHashMap<K, (V, bool)>);

impl<K, V> Default for Recent<K, V> {
    fn default() -> Self {
        Self(FxHashMap::default())
    }
}

impl<K: Eq + Hash, V: Clone> Recent<K, V> {
    pub(super) fn get(&mut self, key: &K) -> Option<V> {
        let (value, used) = self.0.get_mut(key)?;
        *used = true;
        Some(value.clone())
    }

    pub(super) fn insert(&mut self, key: K, value: &V) {
        self.0.insert(key, (value.clone(), true));
    }

    fn sweep(&mut self) {
        self.0.retain(|_, (_, used)| std::mem::take(used));
    }
}

#[derive(Default, PartialEq, Eq, Hash)]
pub(super) struct GroupKey {
    textures: Vec<TextureKey>,
    buffers: Vec<BufferBinding>,
    samplers: Vec<SamplerKey>,
}

impl GroupKey {
    pub(super) fn refill(
        &mut self,
        tracker: &Tracker,
        textures: &[TextureBinding],
        buffers: &[BufferBinding],
        samplers: &[SamplerBinding],
    ) {
        self.textures.clear();
        self.textures.reserve_exact(textures.len());
        self.textures
            .extend(textures.iter().map(|entry| TextureKey::new(tracker, entry)));
        self.buffers.clear();
        self.buffers.reserve_exact(buffers.len());
        self.buffers.extend_from_slice(buffers);
        self.samplers.clear();
        self.samplers.reserve_exact(samplers.len());
        self.samplers.extend(samplers.iter().map(SamplerKey::from));
    }

    pub(super) fn shrink_to_fit(&mut self) {
        self.textures.shrink_to_fit();
        self.buffers.shrink_to_fit();
        self.samplers.shrink_to_fit();
    }
}

/// The allocation key stands for the exact wgpu texture in this arena. A different native view
/// of that texture is equivalent only if its full descriptor and ordered version also match.
#[derive(PartialEq, Eq, Hash)]
struct TextureKey {
    allocation: AllocationKey,
    generation: u64,
    version: u32,
    range: TextureRange,
    format: wgpu::TextureFormat,
    dimension: wgpu::TextureViewDimension,
    usage: wgpu::TextureUsages,
    samples: u32,
    semantic: Semantic,
    binding: u32,
    visibility: wgpu::ShaderStages,
    kind: TextureBindingKind,
}

impl TextureKey {
    fn new(tracker: &Tracker, binding: &TextureBinding) -> Self {
        let view = &binding.view;
        Self {
            allocation: view.allocation(),
            generation: tracker.texture_generation(view.allocation()),
            version: view.version(),
            range: view.range().clone(),
            format: view.format(),
            dimension: view.dimension(),
            usage: view.usage(),
            samples: binding.samples,
            semantic: binding.semantic,
            binding: binding.binding,
            visibility: binding.visibility,
            kind: binding.kind,
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
struct SamplerKey {
    handle: wgpu::Sampler,
    kind: wgpu::SamplerBindingType,
    binding: u32,
    visibility: wgpu::ShaderStages,
}

impl From<&SamplerBinding> for SamplerKey {
    fn from(entry: &SamplerBinding) -> Self {
        Self {
            handle: entry.sampler.sampler().clone(),
            kind: entry.sampler.kind(),
            binding: entry.binding,
            visibility: entry.visibility,
        }
    }
}

/// A checked draw's identity: its pipeline, bind groups and the geometry's buffers, ranges and
/// instances. The geometry is shared with the planned draw, so a lookup clones no buffer views
/// and only the instance range, which a draw sets for itself, stands in for the geometry's own.
pub(super) struct DrawKey {
    pub(super) pipeline: PipelineCacheKey,
    pub(super) groups: Vec<wgpu::BindGroup>,
    pub(super) geometry: Arc<PlannedGeometry>,
    pub(super) instances: Range<u32>,
    /// The draw args buffer a compute dispatch writes, which replaces `instances` when present.
    pub(super) indirect: Option<BufferView>,
}

impl PartialEq for DrawKey {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&self.geometry.draw, &other.geometry.draw);
        self.pipeline == other.pipeline
            && self.instances == other.instances
            && self.indirect == other.indirect
            && self.groups == other.groups
            && (Arc::ptr_eq(&self.geometry, &other.geometry)
                || (a.vertex_buffers == b.vertex_buffers
                    && a.index == b.index
                    && a.elements == b.elements
                    && a.base_vertex == b.base_vertex))
    }
}

impl Eq for DrawKey {}

impl Hash for DrawKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let draw = &self.geometry.draw;
        self.pipeline.hash(state);
        self.groups.hash(state);
        draw.vertex_buffers.hash(state);
        draw.index.hash(state);
        draw.elements.hash(state);
        draw.base_vertex.hash(state);
        self.instances.hash(state);
        self.indirect.hash(state);
    }
}

/// The content key of a pipeline request and its ordered bind-group layouts, kept across frames
/// so a warm draw with unchanged inputs finds its key by verified equality instead of hashing
/// the descriptors again.
pub(super) struct PipelineFingerprint {
    pub(super) key: PipelineCacheKey,
    /// Whether this call hashed the shape: `false` when an earlier held shape matched by
    /// verified equality, which is the warm path. Only tests and test-support metrics read
    /// it; a production build has no reader, so the field exists only where one does.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) hashed: bool,
    /// Whether this call built an owned shape: `false` when a held shape matched in place.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) shaped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct PipelineCacheKey {
    digest: blake3::Hash,
    collision: usize,
}

/// Everything a pipeline request's key covers, as plain data that verifies by equality: the
/// program's identity (its stages and layouts), the whole state, the target signature, the
/// effective colors, the vertex layouts and the primitive, plus the ordered layout entries of
/// each checked bind group.
///
/// The state derives only `PartialEq`, so the shape compares by it too: a state whose parts are
/// all equal compares equal here, and a NaN depth bias is the one value that never does.
#[derive(Clone, PartialEq)]
struct PipelineShape {
    kind: &'static str,
    program: blake3::Hash,
    state: crate::state::RenderState,
    signature: crate::packet::TargetSignature,
    colors: Vec<crate::state::ColorState>,
    layouts: Vec<(u64, wgpu::VertexStepMode, Vec<wgpu::VertexAttribute>)>,
    primitive: crate::primitive::Primitive,
    groups: Vec<Vec<wgpu::BindGroupLayoutEntry>>,
}

impl PipelineShape {
    /// Whether `of(kind, request, bindings)` would equal this shape, compared field by field
    /// without building it.
    fn matches(
        &self,
        kind: &'static str,
        request: &PipelineRequest<'_>,
        bindings: &[CheckedBindings],
    ) -> bool {
        self.kind == kind
            && self.program == request.program.identity
            && self.signature == request.signature
            && self.primitive == request.primitive
            && self.colors == request.colors
            && self.layouts.len() == request.layouts.len()
            && self.groups.len() == bindings.len()
            && self.state == *request.state
            && self.layouts.iter().zip(request.layouts).all(
                |((stride, step, attributes), layout)| {
                    *stride == layout.stride
                        && *step == layout.step
                        && attributes.as_slice() == layout.attributes
                },
            )
            && self
                .groups
                .iter()
                .zip(bindings)
                .all(|(entries, group)| entries.as_slice() == group.layout_entries())
    }

    fn index(&self) -> ShapeIndex {
        ShapeIndex {
            kind: self.kind,
            program: self.program,
            signature: self.signature,
        }
    }

    fn of(kind: &'static str, request: &PipelineRequest<'_>, bindings: &[CheckedBindings]) -> Self {
        Self {
            kind,
            program: request.program.identity,
            state: request.state.clone(),
            signature: request.signature,
            colors: request.colors.to_vec(),
            layouts: request
                .layouts
                .iter()
                .map(|layout| (layout.stride, layout.step, layout.attributes.to_vec()))
                .collect(),
            primitive: request.primitive,
            groups: bindings
                .iter()
                .map(|b| b.layout_entries().to_vec())
                .collect(),
        }
    }

    /// The content key this shape hashes to: the program's identity, the whole state, the
    /// signature, the effective colors, the vertex layouts, the primitive and the ordered layout
    /// entries of each group, in the order `Key` feeds them.
    fn key(&self) -> blake3::Hash {
        let mut key = Key::new(self.kind);
        key.hash(self.program);
        key.value(&self.state);
        key.value(&self.signature);
        key.value(&self.colors);
        for (stride, step, attributes) in &self.layouts {
            key.value(&(*stride, *step, attributes.as_slice()));
        }
        key.value(&self.primitive);
        key.value(&self.groups.len());
        for entries in &self.groups {
            key.value(entries);
        }
        key.finish()
    }
}

/// What narrows the held shapes a request can equal: its kind, program and target signature.
/// A shape's index is part of the shape, so a request equal to a shape has that shape's index.
#[derive(PartialEq, Eq, Hash)]
struct ShapeIndex {
    kind: &'static str,
    program: blake3::Hash,
    signature: crate::packet::TargetSignature,
}

/// The pipeline keys of an arena, kept while the arena lives. A key is stored once per distinct
/// input shape; a request whose inputs equal a held shape returns that shape's key without
/// hashing or building a shape, and a request with a new shape hashes once and joins the table.
#[derive(Default)]
pub(super) struct PipelineFingerprints {
    held: Vec<(PipelineShape, PipelineCacheKey)>,
    /// The positions in `held` of the shapes with each index.
    by_index: FxHashMap<ShapeIndex, Vec<usize>>,
}

impl PipelineFingerprints {
    /// The key of `request` over `bindings`: the key of an equal held shape, or a newly hashed
    /// one. Under test or test-support, `hashed` says whether this call hashed and `shaped`
    /// whether it built a shape; a warm draw with unchanged inputs does neither.
    pub(super) fn key_of(
        &mut self,
        kind: &'static str,
        request: &PipelineRequest<'_>,
        bindings: &[CheckedBindings],
    ) -> PipelineFingerprint {
        let index = ShapeIndex {
            kind,
            program: request.program.identity,
            signature: request.signature,
        };
        if let Some(key) = self.find(&index, |held| held.matches(kind, request, bindings)) {
            return PipelineFingerprint {
                key,
                #[cfg(any(test, feature = "test-support"))]
                hashed: false,
                #[cfg(any(test, feature = "test-support"))]
                shaped: false,
            };
        }
        self.insert(
            PipelineShape::of(kind, request, bindings),
            PipelineShape::key,
        )
    }

    fn find(
        &self,
        index: &ShapeIndex,
        matches: impl Fn(&PipelineShape) -> bool,
    ) -> Option<PipelineCacheKey> {
        self.by_index
            .get(index)?
            .iter()
            .map(|&at| &self.held[at])
            .find(|(held, _)| matches(held))
            .map(|(_, key)| *key)
    }

    #[cfg(test)]
    fn key_of_shape(
        &mut self,
        shape: PipelineShape,
        digest: impl FnOnce(&PipelineShape) -> blake3::Hash,
    ) -> PipelineFingerprint {
        if let Some(key) = self.find(&shape.index(), |held| held == &shape) {
            return PipelineFingerprint {
                key,
                hashed: false,
                shaped: true,
            };
        }
        self.insert(shape, digest)
    }

    fn insert(
        &mut self,
        shape: PipelineShape,
        digest: impl FnOnce(&PipelineShape) -> blake3::Hash,
    ) -> PipelineFingerprint {
        let digest = digest(&shape);
        let key = PipelineCacheKey {
            digest,
            collision: self
                .held
                .iter()
                .filter(|(_, held)| held.digest == digest)
                .count(),
        };
        self.by_index
            .entry(shape.index())
            .or_default()
            .push(self.held.len());
        self.held.push((shape, key));
        PipelineFingerprint {
            key,
            #[cfg(any(test, feature = "test-support"))]
            hashed: true,
            #[cfg(any(test, feature = "test-support"))]
            shaped: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PipelineFingerprints, PipelineShape};

    fn valid_shape(kind: &'static str, program: u8) -> PipelineShape {
        PipelineShape {
            kind,
            program: blake3::hash(&[program]),
            state: crate::state::RenderState::fullscreen(),
            signature: crate::packet::TargetSignature::new(
                &[wgpu::TextureFormat::Rgba8Unorm],
                None,
                1,
            )
            .unwrap(),
            colors: vec![crate::state::ColorState {
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }],
            layouts: Vec::new(),
            primitive: crate::primitive::Primitive::TRIANGLE_LIST,
            groups: Vec::new(),
        }
    }

    fn warm_matches_fresh(shape: PipelineShape) {
        let collide = |_: &PipelineShape| blake3::Hash::from_bytes([0; 32]);
        let baseline = valid_shape("offscreen camera", 1);
        let mut warm_cache = PipelineFingerprints::default();
        warm_cache.key_of_shape(baseline.clone(), collide);
        let warm = warm_cache.key_of_shape(shape.clone(), collide);
        let mut fresh_cache = PipelineFingerprints::default();
        fresh_cache.key_of_shape(baseline, collide);
        let fresh = fresh_cache.key_of_shape(shape, collide);
        assert_eq!(warm.key, fresh.key);
    }
    fn shape_with_vertex_layout() -> PipelineShape {
        let mut shape = valid_shape("offscreen camera", 1);
        shape.layouts.push((
            12,
            wgpu::VertexStepMode::Vertex,
            vec![wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            }],
        ));
        shape
    }

    #[test]
    fn distinct_camera_and_fullscreen_shapes_survive_a_digest_collision() {
        let mut fingerprints = PipelineFingerprints::default();
        let collide = |_: &PipelineShape| blake3::Hash::from_bytes([0; 32]);
        let camera = fingerprints.key_of_shape(valid_shape("offscreen camera", 1), collide);
        let fullscreen = fingerprints.key_of_shape(valid_shape("offscreen fullscreen", 1), collide);

        assert_ne!(camera.key, fullscreen.key);
        let warm = fingerprints.key_of_shape(valid_shape("offscreen camera", 1), collide);
        assert_eq!(warm.key, camera.key);
        assert!(!warm.hashed);
        let pipelines = rustc_hash::FxHashMap::from_iter([
            (camera.key, "camera"),
            (fullscreen.key, "fullscreen"),
        ]);
        assert_eq!(pipelines.get(&camera.key), Some(&"camera"));
        assert_eq!(pipelines.get(&fullscreen.key), Some(&"fullscreen"));

        let layout_shape = shape_with_vertex_layout();
        let layout = fingerprints.key_of_shape(layout_shape.clone(), collide);
        warm_matches_fresh(layout_shape.clone());
        assert_eq!(
            fingerprints.key_of_shape(layout_shape, collide).key,
            layout.key
        );
        let mut target_shape = valid_shape("offscreen camera", 1);
        target_shape.signature =
            crate::packet::TargetSignature::new(&[wgpu::TextureFormat::Bgra8Unorm], None, 1)
                .unwrap();
        let target = fingerprints.key_of_shape(target_shape.clone(), collide);
        warm_matches_fresh(target_shape.clone());
        assert_eq!(
            fingerprints.key_of_shape(target_shape, collide).key,
            target.key
        );
        let mut primitive_shape = valid_shape("offscreen camera", 1);
        primitive_shape.primitive =
            crate::primitive::Primitive::new(wgpu::PrimitiveTopology::LineList, None);
        let primitive = fingerprints.key_of_shape(primitive_shape.clone(), collide);
        warm_matches_fresh(primitive_shape.clone());
        assert_eq!(
            fingerprints.key_of_shape(primitive_shape, collide).key,
            primitive.key
        );
        let mut color_shape = valid_shape("offscreen camera", 1);
        color_shape.colors[0].write_mask = wgpu::ColorWrites::RED;
        let color = fingerprints.key_of_shape(color_shape.clone(), collide);
        warm_matches_fresh(color_shape.clone());
        assert_eq!(
            fingerprints.key_of_shape(color_shape, collide).key,
            color.key
        );
        assert_ne!(camera.key, layout.key);
        assert_ne!(camera.key, target.key);
        assert_ne!(camera.key, primitive.key);
        assert_ne!(camera.key, color.key);
    }

    #[test]
    fn an_indexed_lookup_agrees_with_a_scan_of_every_held_shape() {
        let formats = [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Bgra8Unorm,
        ];
        let mut shapes = Vec::new();
        for kind in ["offscreen camera", "offscreen fullscreen"] {
            for program in 0..3 {
                for format in formats {
                    for mask in [wgpu::ColorWrites::ALL, wgpu::ColorWrites::RED] {
                        let mut shape = valid_shape(kind, program);
                        shape.signature =
                            crate::packet::TargetSignature::new(&[format], None, 1).unwrap();
                        shape.colors[0].write_mask = mask;
                        shapes.push(shape);
                    }
                }
            }
        }
        let collide = |_: &PipelineShape| blake3::Hash::from_bytes([0; 32]);
        let mut fingerprints = PipelineFingerprints::default();
        let keys: Vec<_> = shapes
            .iter()
            .map(|shape| fingerprints.key_of_shape(shape.clone(), collide).key)
            .collect();
        for (at, shape) in shapes.iter().enumerate() {
            let again = fingerprints.key_of_shape(shape.clone(), collide);
            assert!(!again.hashed, "shape {at}");
            assert_eq!(again.key, keys[at], "shape {at}");
            let scanned = shapes.iter().position(|held| held == shape).unwrap();
            assert_eq!(scanned, at);
        }
        let distinct: std::collections::HashSet<_> = keys.iter().collect();
        assert_eq!(distinct.len(), shapes.len());
    }
}
