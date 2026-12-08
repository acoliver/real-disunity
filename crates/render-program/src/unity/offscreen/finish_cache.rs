//! Reuse immutable checked resources within one arena; pass uses and uploads stay frame-local.

use std::collections::HashMap;
use std::hash::Hash;

use worldrunner_render_gpu::submission::FrameLease;
use worldrunner_render_post::contracts::{
    AllocationKey, BufferBinding, CheckedBindings, CheckedDraw, DrawGeometry, ResourceImportKeys,
    SamplerBinding, Semantic, TextureBinding, TextureBindingKind, TextureRange,
};

use super::tracker::Tracker;

#[derive(Default)]
pub(super) struct FinishCache {
    lease: Option<FrameLease>,
    imports: ResourceImportKeys,
    pub(super) groups: Recent<GroupKey, CheckedBindings>,
    pub(super) draws: Recent<DrawKey, CheckedDraw>,
}

impl FinishCache {
    pub(super) fn begin(&mut self, lease: &FrameLease) -> ResourceImportKeys {
        if !self.lease.as_ref().is_some_and(|old| old.same_owner(lease)) {
            *self = Self {
                lease: Some(lease.clone()),
                ..Self::default()
            };
        }
        std::mem::take(&mut self.imports)
    }

    pub(super) fn end(&mut self, imports: ResourceImportKeys) {
        self.groups.sweep();
        self.draws.sweep();
        self.imports = imports;
    }
}

pub(super) struct Recent<K, V>(HashMap<K, (V, bool)>);

impl<K, V> Default for Recent<K, V> {
    fn default() -> Self {
        Self(HashMap::new())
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

#[derive(PartialEq, Eq, Hash)]
pub(super) struct GroupKey {
    textures: Vec<TextureKey>,
    buffers: Vec<BufferBinding>,
    samplers: Vec<SamplerKey>,
}

impl GroupKey {
    pub(super) fn new(
        tracker: &Tracker,
        textures: &[TextureBinding],
        buffers: &[BufferBinding],
        samplers: &[SamplerBinding],
    ) -> Self {
        Self {
            textures: textures
                .iter()
                .map(|entry| TextureKey::new(tracker, entry))
                .collect(),
            buffers: buffers.to_vec(),
            samplers: samplers.iter().map(SamplerKey::from).collect(),
        }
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
    pub(super) pipeline: blake3::Hash,
    pub(super) groups: Vec<wgpu::BindGroup>,
    pub(super) geometry: DrawGeometry,
}
