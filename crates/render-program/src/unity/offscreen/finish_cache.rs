//! Reuse immutable checked resources within one arena; pass uses and uploads stay frame-local.

use rustc_hash::FxHashMap;
use std::hash::Hash;

use worldrunner_render_gpu::submission::FrameLease;
use worldrunner_render_post::contracts::{
    AllocationKey, BufferBinding, CheckedBindings, CheckedDraw, DrawGeometry, DrawRecording,
    RasterId, ResourceImportKeys, SamplerBinding, Semantic, TextureBinding, TextureBindingKind,
    TextureRange,
};

use crate::packet::PipelineRequest;
use crate::pipeline_key::Key;

use super::build_metrics::BuildKind;
use super::tracker::Tracker;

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

#[derive(PartialEq, Eq, Hash)]
pub(super) struct DrawKey {
    pub(super) pipeline: PipelineCacheKey,
    pub(super) groups: Vec<wgpu::BindGroup>,
    pub(super) geometry: DrawGeometry,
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

/// The pipeline keys of an arena, kept while the arena lives. A key is stored once per distinct
/// input shape; a request whose inputs equal a held shape returns that shape's key without
/// hashing, and a request with a new shape hashes once and joins the table.
#[derive(Default)]
pub(super) struct PipelineFingerprints(Vec<(PipelineShape, PipelineCacheKey)>);

impl PipelineFingerprints {
    /// The key of `request` over `bindings`: the key of an equal held shape, or a newly hashed
    /// one. Under test or test-support, `hashed` says whether this call hashed; a warm draw
    /// with unchanged inputs is not hashed.
    pub(super) fn key_of(
        &mut self,
        kind: &'static str,
        request: &PipelineRequest<'_>,
        bindings: &[CheckedBindings],
    ) -> PipelineFingerprint {
        let shape = PipelineShape::of(kind, request, bindings);
        self.key_of_shape(shape, PipelineShape::key)
    }

    fn key_of_shape(
        &mut self,
        shape: PipelineShape,
        digest: impl FnOnce(&PipelineShape) -> blake3::Hash,
    ) -> PipelineFingerprint {
        if let Some((_, key)) = self.0.iter().find(|(held, _)| held == &shape) {
            return PipelineFingerprint {
                key: *key,
                #[cfg(any(test, feature = "test-support"))]
                hashed: false,
            };
        }
        let digest = digest(&shape);
        let key = PipelineCacheKey {
            digest,
            collision: self
                .0
                .iter()
                .filter(|(_, held)| held.digest == digest)
                .count(),
        };
        self.0.push((shape, key));
        PipelineFingerprint {
            key,
            #[cfg(any(test, feature = "test-support"))]
            hashed: true,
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

        let mut layout_shape = valid_shape("offscreen camera", 1);
        layout_shape.layouts.push((
            12,
            wgpu::VertexStepMode::Vertex,
            vec![wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            }],
        ));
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
}
