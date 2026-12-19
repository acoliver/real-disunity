//! Expanded glyph coverage that outlives one overlay rebuild.
use std::collections::BTreeMap;
use std::sync::Arc;
use worldrunner_render_plan::{
    SceneTexture, TexelFormat, TextureColorSpace, TextureFilter, TextureSampler, TextureWrap,
};
use worldrunner_world_simulation::presentation::CoverageTexture;

/// The allocation address of the source bytes and the atlas size.
type Key = (usize, u32, u32);

#[derive(Debug)]
struct Entry {
    /// Held so the address in the key cannot be reused by a different atlas while the entry lives.
    _source: Arc<[u8]>,
    texture: Arc<SceneTexture>,
    used: bool,
}

/// Remembers the RGBA texture made from each single-channel coverage atlas, so a rebuild whose
/// atlas did not change shares the earlier texture allocation and the viewer can recognise it by
/// pointer. The owner of the overlay keeps one cache across its rebuilds.
#[derive(Debug, Default)]
pub struct CoverageCache {
    entries: BTreeMap<Key, Entry>,
}

impl CoverageCache {
    /// How many expanded atlases the cache holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Starts a rebuild: no entry counts as used until the rebuild asks for it.
    pub(super) fn begin(&mut self) {
        for entry in self.entries.values_mut() {
            entry.used = false;
        }
    }

    /// Ends a successful rebuild, dropping the atlases it did not use.
    pub(super) fn finish(&mut self) {
        self.entries.retain(|_, entry| entry.used);
    }

    /// The texture of `atlas`, expanded the first time its bytes are seen.
    pub(super) fn texture(&mut self, atlas: &CoverageTexture) -> Arc<SceneTexture> {
        let key = (
            Arc::as_ptr(&atlas.bytes).cast::<u8>() as usize,
            atlas.width,
            atlas.height,
        );
        let entry = self.entries.entry(key).or_insert_with(|| Entry {
            _source: atlas.bytes.clone(),
            texture: Arc::new(expand(atlas.width, atlas.height, &atlas.bytes)),
            used: false,
        });
        entry.used = true;
        entry.texture.clone()
    }
}

fn expand(width: u32, height: u32, bytes: &[u8]) -> SceneTexture {
    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width,
        height,
        mips: 1,
        bytes: bytes
            .iter()
            .flat_map(|&alpha| [255, 255, 255, alpha])
            .collect(),
    }
    .with_sampler(TextureSampler {
        filter: TextureFilter::Bilinear,
        wrap_u: TextureWrap::Clamp,
        wrap_v: TextureWrap::Clamp,
    })
}
