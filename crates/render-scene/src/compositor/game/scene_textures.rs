//! The resident scene textures a game's passes sample: the textures the stock renderer uploaded
//! for the scene the frame draws, lent by scene texture handle so a game never uploads a copy.
use super::lent::{FrameInputError, Lent};
use std::sync::{Arc, Weak};
use worldrunner_render_plan::TextureHandle;
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::Import;

/// Why a lent scene texture cannot be bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrameSceneTextureError {
    #[error("scene texture {handle} is not in the resident table of {resident}")]
    Unknown { handle: u32, resident: usize },
    #[error("scene texture {handle} is not two-dimensional, so it has no 2D array view")]
    NotTwoDimensional { handle: u32 },
}

/// The resident textures of the scene the frame in flight draws, indexed by scene texture
/// handle: every texture of the scene's table, uploaded once from its prepared payload (with any
/// texture tier the host chose), including those appended since. One snapshot is shared by every
/// frame until the table changes.
#[derive(Clone, Debug)]
pub struct FrameSceneTextures {
    textures: Arc<[wgpu::Texture]>,
    /// The normal map of each water body the renderer has installed.
    water_normals: Arc<[Option<TextureHandle>]>,
}

/// Why the installed water's normal map cannot be lent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrameWaterNormalError {
    #[error("the renderer has no water installed")]
    NoWater,
    #[error("water body {body} is not among the {bodies} installed")]
    UnknownBody { body: usize, bodies: usize },
    #[error("water body {body} has no normal map")]
    NoNormalMap { body: usize },
    #[error(transparent)]
    Texture(#[from] FrameSceneTextureError),
}

impl FrameSceneTextures {
    pub(crate) fn new(
        textures: Arc<[wgpu::Texture]>,
        water_normals: Arc<[Option<TextureHandle>]>,
    ) -> Self {
        Self {
            textures,
            water_normals,
        }
    }

    /// The normal map of installed water body `body`, for the binding sourced from `semantic`:
    /// the resident texture the body's settings name, through its default view. It is read from
    /// the water settings the renderer was configured with, so it does not depend on whether
    /// the stock passes draw the water.
    ///
    /// # Errors
    /// [`FrameWaterNormalError::NoWater`] when the renderer has no water installed,
    /// [`FrameWaterNormalError::UnknownBody`] beyond the installed bodies and
    /// [`FrameWaterNormalError::NoNormalMap`] for a body without a normal map.
    pub fn water_normal_map(
        &self,
        semantic: EngineSemantic,
        body: usize,
    ) -> Result<Import, FrameWaterNormalError> {
        let handle = self.water_normal_handle(body)?;
        Ok(self.import(semantic, handle)?)
    }

    /// The resident handle of installed water body `body`'s normal map.
    ///
    /// # Errors
    /// As [`Self::water_normal_map`].
    pub fn water_normal_handle(&self, body: usize) -> Result<TextureHandle, FrameWaterNormalError> {
        let bodies = self.water_normals.len();
        if bodies == 0 {
            return Err(FrameWaterNormalError::NoWater);
        }
        let Some(handle) = self.water_normals.get(body) else {
            return Err(FrameWaterNormalError::UnknownBody { body, bodies });
        };
        handle
            .as_ref()
            .copied()
            .ok_or(FrameWaterNormalError::NoNormalMap { body })
    }

    /// Textures in the resident table.
    pub fn len(&self) -> usize {
        self.textures.len()
    }

    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }

    /// The texture of `handle`, through its default view, for the binding sourced from
    /// `semantic`.
    ///
    /// # Errors
    /// [`FrameSceneTextureError::Unknown`] for a handle beyond the resident table.
    pub fn import(
        &self,
        semantic: EngineSemantic,
        handle: TextureHandle,
    ) -> Result<Import, FrameSceneTextureError> {
        let texture = self.texture(handle)?;
        Ok(Import::texture(
            semantic,
            texture.clone(),
            texture.create_view(&wgpu::TextureViewDescriptor::default()),
        ))
    }

    /// The texture of `handle` viewed as a 2D array of all its layers and mips, for a binding
    /// the shader declares as a 2D texture array (HLSL `Texture2DArray`, WGSL
    /// `texture_2d_array`). A one-layer scene texture is a one-layer array, which the program
    /// reads as layer 0.
    ///
    /// # Errors
    /// [`FrameSceneTextureError::Unknown`] for a handle beyond the resident table and
    /// [`FrameSceneTextureError::NotTwoDimensional`] for a texture whose dimension is not 2D.
    pub fn import_array(
        &self,
        semantic: EngineSemantic,
        handle: TextureHandle,
    ) -> Result<Import, FrameSceneTextureError> {
        let texture = self.texture(handle)?;
        if texture.dimension() != wgpu::TextureDimension::D2 {
            return Err(FrameSceneTextureError::NotTwoDimensional {
                handle: handle.raw(),
            });
        }
        Ok(Import::texture_array(
            semantic,
            texture.clone(),
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            }),
        ))
    }

    fn texture(&self, handle: TextureHandle) -> Result<&wgpu::Texture, FrameSceneTextureError> {
        usize::try_from(handle.raw())
            .ok()
            .and_then(|index| self.textures.get(index))
            .ok_or(FrameSceneTextureError::Unknown {
                handle: handle.raw(),
                resident: self.textures.len(),
            })
    }

    /// Whether `other` is the same snapshot: the same table, so anything built from one binds
    /// the textures the other would. An append or a texture replacement makes a new snapshot.
    pub fn same_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.textures, &other.textures)
    }
}

/// Where a game reads the resident scene textures of the frame in flight.
///
/// Every route publishes them before any game feature prepares: with the lent terrain in the
/// frame, and also inside a depth prefix that a route submits ahead of the frame, because the
/// textures are resident scene content rather than a product of the frame, so a depth-prefix
/// feature may read them. The textures are the renderer's own: sample them, never write them,
/// and take them again each frame.
#[derive(Clone, Debug, Default)]
pub struct FrameSceneTexturesHandle(Lent<FrameSceneTextures>);

impl FrameSceneTexturesHandle {
    /// The textures of the frame now being prepared.
    ///
    /// # Errors
    /// [`FrameInputError::OutsideFrame`] outside a frame and [`FrameInputError::NotPrepared`]
    /// before the route has published them.
    pub fn current(&self) -> Result<FrameSceneTextures, FrameInputError> {
        self.0.current()
    }

    pub(crate) fn publish(&self, textures: impl FnOnce() -> FrameSceneTextures) {
        self.0.publish_with(textures);
    }

    pub(crate) fn empty(&self) {
        self.0.empty();
    }
}

/// A cache of the default views of installed water bodies' normal maps, keyed by the
/// texture table, the resolved handle and the body. The view is reused while the table,
/// handle and body stay the same, and invalidated on any change, so a replacement at the
/// same handle or a remapped body rebinds on the next frame.
#[derive(Default)]
pub struct SceneViewCache {
    entry: Option<CachedNormal>,
}

struct CachedNormal {
    table: Weak<[wgpu::Texture]>,
    handle: TextureHandle,
    body: usize,
    view: wgpu::TextureView,
}

impl SceneViewCache {
    /// The normal map of installed water body `body`, for the binding sourced from
    /// `semantic`, through a default view the cache reuses while the texture table, the
    /// resolved handle and the body stay the same. The semantic is reapplied on every
    /// call, so a cached view still binds the current frame's binding.
    ///
    /// # Errors
    /// As [`FrameSceneTextures::water_normal_map`].
    pub fn water_normal(
        &mut self,
        textures: &FrameSceneTextures,
        body: usize,
        semantic: EngineSemantic,
    ) -> Result<Import, FrameWaterNormalError> {
        let handle = match textures.water_normal_handle(body) {
            Ok(handle) => handle,
            Err(error) => {
                self.entry = None;
                return Err(error);
            }
        };
        if let Some(cached) = &self.entry
            && cached
                .table
                .upgrade()
                .is_some_and(|table| Arc::ptr_eq(&table, &textures.textures))
            && cached.handle == handle
            && cached.body == body
        {
            return Ok(Import::texture(
                semantic,
                textures.texture(handle)?.clone(),
                cached.view.clone(),
            ));
        }
        self.entry = None;
        let texture = textures.texture(handle)?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.entry = Some(CachedNormal {
            table: Arc::downgrade(&textures.textures),
            handle,
            body,
            view: view.clone(),
        });
        Ok(Import::texture(semantic, texture.clone(), view))
    }
}

impl From<FrameSceneTextureError> for worldrunner_render_post::FrameError {
    fn from(error: FrameSceneTextureError) -> Self {
        Self::FeaturePreparation {
            feature: "frame scene textures",
            reason: error.to_string(),
        }
    }
}

impl crate::compositor::FrameRenderer {
    /// Drops snapshots that can retain texture or mesh storage replaced between frames.
    pub(crate) fn empty_replaced_scene_lends(&self) {
        self.game_textures.empty();
        self.game.meshes.empty();
        if let Some(engine) = &self.game.engine {
            engine.empty_scene();
        }
    }

    /// Lends `gpu`'s resident textures and meshes to the game's features, when there are any.
    /// Every route calls it before features prepare, and the depth prefix calls it before its
    /// game passes.
    pub(crate) fn publish_game_scene(&self, gpu: &crate::draw::SceneGpu) {
        if self.game.features > 0 {
            self.game_textures
                .publish(|| FrameSceneTextures::new(gpu.lent_textures(), self.water_normals()));
            self.game.meshes.publish(|| gpu.game_meshes());
            if let Some(engine) = &self.game.engine {
                engine.publish_scene(super::SceneSources {
                    textures: gpu.lent_textures(),
                    terrain: gpu.lent_terrain(),
                });
            }
        }
    }

    /// The normal map handle of each water body installed on this renderer.
    fn water_normals(&self) -> Arc<[Option<TextureHandle>]> {
        self.water.as_ref().map_or_else(
            || Arc::from([]),
            |water| {
                water
                    .settings
                    .iter()
                    .map(|body| body.material.normal)
                    .collect()
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameSceneTextureError, FrameSceneTextures, SceneViewCache};
    use crate::device::GpuContext;
    use crate::test_support::SceneTestSession;
    use worldrunner_render_plan::TextureHandle;
    use worldrunner_render_program::binding::EngineSemantic;

    fn texture(context: &GpuContext, dimension: wgpu::TextureDimension) -> wgpu::Texture {
        context.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("scene texture test"),
            size: wgpu::Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 2,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    }

    #[test]
    fn an_array_view_needs_a_two_dimensional_texture_in_the_table() {
        let _session = SceneTestSession::acquire();
        let context =
            GpuContext::shared_for_test_with_features(wgpu::Features::empty()).expect("a test GPU");
        let textures = FrameSceneTextures::new(
            [
                texture(&context, wgpu::TextureDimension::D2),
                texture(&context, wgpu::TextureDimension::D3),
            ]
            .into(),
            super::Arc::from([]),
        );
        let semantic = EngineSemantic::named("scene");
        assert!(
            textures
                .import_array(semantic.clone(), TextureHandle::from_raw(0))
                .is_ok()
        );
        assert_eq!(
            textures
                .import_array(semantic.clone(), TextureHandle::from_raw(1))
                .err(),
            Some(FrameSceneTextureError::NotTwoDimensional { handle: 1 })
        );
        assert_eq!(
            textures
                .import_array(semantic, TextureHandle::from_raw(2))
                .err(),
            Some(FrameSceneTextureError::Unknown {
                handle: 2,
                resident: 2
            })
        );
    }

    #[test]
    fn view_cache_does_not_retain_a_retired_scene_table() {
        let _session = SceneTestSession::acquire();
        let context =
            GpuContext::shared_for_test_with_features(wgpu::Features::empty()).expect("a test GPU");
        let mut cache = SceneViewCache::default();
        let table = std::sync::Arc::new([texture(&context, wgpu::TextureDimension::D2)]);
        let weak = std::sync::Arc::downgrade(&table);
        let textures = FrameSceneTextures::new(
            table.clone(),
            std::sync::Arc::from([Some(TextureHandle::from_raw(0))]),
        );
        cache
            .water_normal(&textures, 0, EngineSemantic::named("normal"))
            .unwrap();
        drop(textures);
        drop(table);
        assert!(
            weak.upgrade().is_none(),
            "the cache must not pin retired textures"
        );
    }

    #[test]
    fn failed_scene_replacement_discards_the_previous_normal_view() {
        let _session = SceneTestSession::acquire();
        let context =
            GpuContext::shared_for_test_with_features(wgpu::Features::empty()).expect("a test GPU");
        let valid = FrameSceneTextures::new(
            [texture(&context, wgpu::TextureDimension::D2)].into(),
            [Some(TextureHandle::from_raw(0))].into(),
        );
        let missing = FrameSceneTextures::new(
            [texture(&context, wgpu::TextureDimension::D2)].into(),
            super::Arc::from([]),
        );
        let mut cache = SceneViewCache::default();
        cache
            .water_normal(&valid, 0, EngineSemantic::named("normal"))
            .unwrap();
        assert!(
            cache
                .water_normal(&missing, 0, EngineSemantic::named("normal"))
                .is_err()
        );
        assert!(cache.entry.is_none());
    }
}
