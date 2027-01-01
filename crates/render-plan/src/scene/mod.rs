//! Closed owned renderer-domain scene model.
//!
//! A [`RenderScene`] is wholly owned CPU state: typed dense handles, owned
//! boxed payloads, and closed renderer-semantic variants. The module carries
//! no paths, no package, profile, or dataset identifiers, no role URI
//! interpretation, no `Default`, no fallback, and no data borrowed from a
//! publication. Every constructor validates its own closure, so an invalid
//! scene cannot exist.
mod blend;
pub use blend::{SceneBlend, SceneBlendKind, SceneBlendSortKey};
#[cfg(test)]
mod contour_tests;
mod material;
mod material_channels;
pub use material_channels::{SceneMaterialChannels, TextureChannel};
mod decal;
mod reducible;
pub use decal::{
    SceneDecal, SceneDecalAlphaMode, SceneDecalAngle, SceneDecalAxis, SceneDecalColorModifier,
    SceneDecalMapping, SceneDecalNormalFrame, SceneDecalReceivers, SceneDecalWriteMask,
};
mod atmosphere;
mod specular_cube;
mod specular_preparation;
pub use specular_cube::{SceneSpecularCube, SceneSpecularCubeFormat};
pub use specular_preparation::SceneSpecularPreparation;
mod celestial_lighting;
pub use celestial_lighting::SceneCelestialLighting;
mod fog_density;
pub use fog_density::SceneFogDensity;
mod scattering;
#[cfg(test)]
mod specular_preparation_tests;
pub use atmosphere::{
    SceneAtmosphere, SceneBackgroundDepthPolicy, SceneCelestialComposition, SceneCelestialDisc,
    SceneCelestialMesh, SceneFogDensityPolicy, SceneHeightFog,
};
pub use scattering::{SceneScattering, SceneScatteringFormat, SceneScatteringModel};
mod direction;
pub use direction::{DIRECTION_MICRO_SCALE, SceneDirection};
mod depth_fitting;
mod depth_footprint;
pub use depth_footprint::{SceneDownsampleRounding, SceneSsaoDepthFootprint};
mod contours;
mod effects;
pub use contours::{SceneContourBlend, SceneContourFill, SceneContourStyle, SceneContours};
mod environment;
pub use environment::{SceneEnvironment, SceneEnvironmentConsumers};
mod smaa;
#[cfg(test)]
mod smaa_tests;
pub use smaa::{SceneSmaaEdgeDetection, SceneSmaaPreset, SceneSmaaSettings};
mod shadow_fade;
mod shadow_sampling;
pub use shadow_sampling::{SceneShadowFilter, SceneShadowSampling};
mod lighting;
mod obscurance;
pub use depth_fitting::{
    SceneDepthAdoption, SceneDepthFitting, SceneDepthMinimumSpan, SceneDepthSplits,
};
pub use lighting::{
    SceneDiffuseEnvironment, SceneDirectDiffuse, SceneRoughnessRemap, SceneSh9,
    SceneSpecularConvention, SceneSpecularOcclusion, SceneSpecularVisibility, SceneSurfaceDisk,
};
pub use obscurance::{SceneSsao, SceneSsaoFilter, SceneSsaoKernel, SceneSsaoReceiver};
mod water;
mod water_optics;
mod water_settings;
mod water_shadow;
pub use water_shadow::{SceneWaterShadowFilter, SceneWaterShadowOffset, SceneWaterShadowResponse};
mod water_terms;
pub use water::{SceneWaterBody, SceneWaterSurface};
pub use water_optics::{SceneWaterOptics, SceneWaterShoreline, SceneWaterTint};
pub use water_settings::SceneWaterSettings;
pub use water_terms::{
    SceneWaterEnvironment, SceneWaterFlowCoordinates, SceneWaterSeedCoordinates,
    SceneWaterSeedSampling, SceneWaterSunDisk, SceneWaterWind, SceneWaterZeroFrequency,
};
mod bloom;
mod exposure;
mod post;
pub use bloom::{
    SceneBloomLevelSelection, SceneBloomRecipe, SceneBloomReduction, SceneBloomTerminal,
    SceneBloomTintPass, SceneBrightCurve, SceneBrightExtraction, SceneGaussianKernelRule,
    SceneGaussianLevel, SceneToneCurveBright,
};
pub use exposure::{SceneExposureAdaptation, ScenePercentileExposure};
mod fxaa;
#[cfg(test)]
mod fxaa_tests;
pub use fxaa::{SceneFxaaKernel, SceneFxaaLuminance, SceneFxaaQuality};
pub use post::{
    SceneAdaptiveExposure, SceneBloom, SceneDisplayGrading, SceneHdrPost, SceneToneMap,
    SceneVignette,
};
mod ssr;
pub use ssr::{
    SceneSsr, SceneSsrComposition, SceneSsrGridDomain, SceneSsrHitFacing, SceneSsrLodMapping,
    SceneSsrPassBehind, SceneSsrPyramid, SceneSsrTraversal,
};
mod declared_vertex;
mod error;
mod foliage_wind;
#[cfg(test)]
mod foliage_wind_tests;
pub use declared_vertex::{
    AttributeFormat, DeclaredAttribute, DeclaredFormatId, DeclaredVertexFormat, DeclaredVertices,
};
mod geometry;
#[cfg(test)]
#[path = "packed_skin_tests.rs"]
mod packed_skin_tests;
mod scene_geometry;
mod transform;
pub use scene_geometry::SceneGeometry;
mod append;
pub use append::{SceneAppend, SceneReplacements};
mod lod_material;
pub use lod_material::SceneLodMaterialSlot;
mod lod_policy;
pub use lod_policy::SceneFoldSampling;
mod skinning;
pub use skinning::{
    SceneAffineMatrix, SceneSkeleton, SceneSkinInfluence, SceneSkinPose, SkeletonHandle,
    SkinPoseHandle,
};
mod fade_coverage;
mod impostor;
mod material_features;
pub use fade_coverage::{
    SceneFadeCoverage, SceneFadeDirection, SceneFadeQuantization, SceneFadeReference,
    threshold_texels,
};
pub use foliage_wind::{
    SceneFoliageWind, SceneFoliageWindShape, SceneWindArc, SceneWindBand, SceneWindPhase,
};
pub use impostor::{
    SceneAtlasSampling, SceneFadeBand, SceneImpostor, SceneImpostorChannels, SceneImpostorLayout,
};
pub use material_features::SceneEmissionColor;
mod translucency;
pub use translucency::{SceneTranslucency, SceneTranslucencyParts};
mod resource;
pub use material_features::{
    SceneAmbientOcclusion, SceneCard, SceneLayerBlend, SceneLayerMode, SceneMaterialFeatures,
    SceneNormalEncoding, SceneNormalY, SceneSurfaceShading, SceneTerrainContact, SceneTint,
    SceneWind,
};
mod terrain;
mod terrain_channels;
#[cfg(test)]
mod terrain_channels_tests;
mod terrain_layered;
pub use terrain_channels::{TerrainLayerChannel, TerrainLayerChannelMap, TerrainLayerTexture};
#[cfg(test)]
mod terrain_layered_tests;
pub use terrain_layered::{
    TerrainColorization, TerrainColorizationChannels, TerrainLayer, TerrainLayeredLayout,
    TerrainLayeredSource, TerrainSplatFilter, TerrainTypeGrid,
};
mod terrain_page_policy;
pub use terrain_page_policy::TerrainPagePolicy;
mod terrain_pages;
pub use terrain_pages::{
    TerrainPageLayout, TerrainPageSettings, TerrainPageSettingsError, TerrainPageSettingsParts,
};
#[cfg(test)]
mod terrain_pages_tests;
pub use effects::{
    DEFAULT_TAA_CLIP_SCALE_MICRO, EFFECTS_MICRO_SCALE, MAXIMUM_SUN_IRRADIANCE_MICRO,
    MAXIMUM_TAA_CLIP_SCALE_MICRO, MINIMUM_TAA_CLIP_SCALE_MICRO, SceneAmbient, SceneAntiAlias,
    SceneCamera, SceneColor, SceneColorGrading, SceneEffects, SceneEffectsParts, ScenePostStage,
    SceneShadowCascades, SceneSky, SceneSun,
};
pub use error::SceneValidationError;
pub use geometry::{
    BillboardPolicy, MeshHandle, ROTATION_MICRO_SCALE, SceneMesh, SceneMeshLod, SceneObject,
    SceneRotation, SceneVertex,
};
mod sampler;
pub use resource::{
    MATERIAL_MICRO_SCALE, MaterialHandle, SceneAlphaMode, SceneCubeDescriptor, SceneDdsDescriptor,
    SceneDdsFormat, SceneMaterial, SceneMaterialParts, SceneResources, SceneTexelDescriptor,
    SceneTexture, SceneTextureDescriptor, TexelFormat, TextureColorSpace, TextureEncoding,
    TextureHandle,
};
pub use sampler::{TextureAnisotropy, TextureFilter, TextureSampler, TextureWrap};
pub use terrain::{
    SceneTerrain, SceneTerrainAppearance, SceneTerrainParts, SceneTerrainSurface, TerrainLodPolicy,
};
pub use transform::SceneTransform;
/// Authored parts adopted by [`RenderScene::new`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneParts {
    /// Texture and material tables.
    pub resources: SceneResources,
    /// Mesh table and ordered objects.
    pub geometry: SceneGeometry,
    /// Optional terrain; its palette resolves against the material table.
    pub terrain: Option<SceneTerrain>,
    /// Optional environmental profile. Absence requests unlit rendering.
    pub effects: Option<SceneEffects>,
}

/// One complete closed renderer-domain scene.
///
/// Instances validate the whole internal closure: object mesh and material
/// handles address their tables, terrain palette handles address the
/// material table, and every child part carries its own validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderScene {
    decals: std::sync::Arc<[SceneDecal]>,
    local_lights: SceneLocalLights,
    resources: SceneResources,
    geometry: SceneGeometry,
    terrain: Option<std::sync::Arc<SceneTerrain>>,
    effects: Option<SceneEffects>,
}

impl RenderScene {
    /// Adopts one scene after validating the complete internal closure.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] when any child part or cross-part
    /// reference violates its invariant.
    pub fn new(parts: SceneParts) -> Result<Self, SceneValidationError> {
        let scene = Self {
            decals: std::sync::Arc::default(),
            local_lights: SceneLocalLights::empty(),
            resources: parts.resources,
            geometry: parts.geometry,
            terrain: parts.terrain.map(std::sync::Arc::new),
            effects: parts.effects,
        };
        scene.validate()?;
        Ok(scene)
    }

    /// Replaces placements and effects while sharing immutable resource tables and terrain.
    ///
    /// # Errors
    /// Returns an error for invalid transforms, effects or cross-table references.
    pub fn with_objects_and_effects(
        &self,
        objects: Vec<SceneObject>,
        effects: Option<SceneEffects>,
    ) -> Result<Self, SceneValidationError> {
        for object in &objects {
            object.transform().validate()?;
        }
        let scene = Self {
            decals: self.decals.clone(),
            local_lights: self.local_lights.clone(),
            resources: self.resources.clone(),
            geometry: SceneGeometry {
                meshes: self.geometry.meshes.clone(),
                objects: objects.into(),
                skeletons: self.geometry.skeletons.clone(),
                skin_poses: self.geometry.skin_poses.clone(),
                declared_formats: self.geometry.declared_formats.clone(),
            },
            terrain: self.terrain.clone(),
            effects,
        };
        scene.geometry.validate()?;
        scene.validate_references()?;
        Ok(scene)
    }

    /// The scene with each `(handle, pose)` taking the place of that pose, in order. Meshes,
    /// resources, objects and terrain are shared.
    ///
    /// # Errors
    ///
    /// The index of the first refused edit and why: a handle beyond the pose table or a pose
    /// with another joint count (see [`SceneGeometry::set_skin_pose`]).
    pub fn with_skin_poses(
        &self,
        poses: &[(SkinPoseHandle, SceneSkinPose)],
    ) -> Result<Self, (usize, SceneValidationError)> {
        let mut geometry = self.geometry.clone();
        for (index, (handle, pose)) in poses.iter().enumerate() {
            geometry
                .set_skin_pose(*handle, pose.clone())
                .map_err(|error| (index, error))?;
        }
        Ok(Self {
            decals: self.decals.clone(),
            local_lights: self.local_lights.clone(),
            resources: self.resources.clone(),
            geometry,
            terrain: self.terrain.clone(),
            effects: self.effects.clone(),
        })
    }

    /// Replaces resource tables while retaining the immutable terrain allocation.
    ///
    /// # Errors
    /// Returns an error if any existing terrain or object reference becomes invalid.
    pub fn with_resources(
        &self,
        resources: SceneResources,
        geometry: SceneGeometry,
        effects: Option<SceneEffects>,
    ) -> Result<Self, SceneValidationError> {
        let scene = Self {
            decals: self.decals.clone(),
            local_lights: self.local_lights.clone(),
            resources,
            geometry,
            terrain: self.terrain.clone(),
            effects,
        };
        scene.validate()?;
        Ok(scene)
    }

    /// Installs, replaces or removes shared immutable terrain, including its layered source.
    ///
    /// # Errors
    /// Returns an error when terrain or its resource references are invalid.
    pub fn with_terrain(
        &self,
        terrain: Option<std::sync::Arc<SceneTerrain>>,
    ) -> Result<Self, SceneValidationError> {
        let scene = Self {
            terrain,
            ..self.clone()
        };
        scene.validate()?;
        Ok(scene)
    }

    /// Returns the texture and material tables.
    #[must_use]
    pub const fn resources(&self) -> &SceneResources {
        &self.resources
    }

    /// Returns the mesh table and ordered objects.
    #[must_use]
    pub const fn geometry(&self) -> &SceneGeometry {
        &self.geometry
    }

    /// Returns the optional terrain.
    #[must_use]
    pub fn terrain(&self) -> Option<&SceneTerrain> {
        self.terrain.as_deref()
    }

    /// Returns the terrain handle itself, so a worker thread can read the immutable terrain
    /// without cloning the scene.
    #[must_use]
    pub const fn shared_terrain(&self) -> Option<&std::sync::Arc<SceneTerrain>> {
        self.terrain.as_ref()
    }

    /// Returns the optional environmental profile.
    #[must_use]
    pub const fn effects(&self) -> Option<&SceneEffects> {
        self.effects.as_ref()
    }

    /// Re-runs the complete internal closure.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] on the first violated invariant.
    pub fn validate(&self) -> Result<(), SceneValidationError> {
        self.resources.validate()?;
        self.geometry.validate()?;
        if let Some(terrain) = &self.terrain {
            terrain.validate()?;
            if let Some(source) = terrain.layered_source() {
                source.validate_resources(terrain, self.resources().textures())?;
            } else if terrain
                .surfaces()
                .iter()
                .any(|surface| surface.appearance().layered.is_some())
            {
                return Err(SceneValidationError::UnsupportedInput {
                    part: "terrain layers require a layered source",
                });
            }
        }
        self.validate_references()
    }

    fn validate_lod_materials(&self, limit: u64) -> Result<(), SceneValidationError> {
        for lod in self.geometry.meshes().iter().flat_map(SceneMesh::lods) {
            for slot in lod.material_slots().into_iter().flatten() {
                require_handle(
                    "LOD material slot",
                    slot.material().raw(),
                    "material",
                    limit,
                )?;
            }
        }
        Ok(())
    }

    fn validate_references(&self) -> Result<(), SceneValidationError> {
        Self::validate_local_lights(&self.local_lights, self.effects.is_some())?;
        self.validate_decals()?;
        if let Some(effects) = &self.effects {
            effects.validate()?;
            if let Some(environment) = effects.environment() {
                environment.validate(&self.resources, effects.specular_convention())?;
            }
        }
        if let Some(atmosphere) = self.effects.as_ref().and_then(SceneEffects::atmosphere) {
            atmosphere.validate_handles(
                table_limit(self.resources.textures().len(), "textures")?,
                table_limit(self.geometry.meshes().len(), "meshes")?,
                table_limit(self.resources.materials().len(), "materials")?,
            )?;
            for mesh in &atmosphere.meshes {
                let material = mesh.material;
                if matches!(
                    self.resources.materials()[material.raw() as usize].alpha_mode(),
                    SceneAlphaMode::Blend(_)
                ) {
                    return Err(SceneValidationError::CelestialBlendMaterial { material });
                }
            }
        }
        let material_limit = table_limit(self.resources.materials().len(), "materials")?;
        let mesh_limit = table_limit(self.geometry.meshes().len(), "meshes")?;
        if let Some(settings) = self.effects.as_ref().and_then(SceneEffects::water_settings) {
            settings.validate_handles(
                table_limit(self.resources.textures().len(), "textures")?,
                mesh_limit,
            )?;
        }
        if let Some(effects) = &self.effects {
            for body in effects.water_bodies() {
                body.material.validate_handles(
                    table_limit(self.resources.textures().len(), "textures")?,
                    mesh_limit,
                )?;
            }
        }
        self.validate_lod_materials(material_limit)?;
        for object in self.geometry.objects() {
            contours::validate_object_id(self.effects.as_ref(), object.contour_id())?;
            require_handle("scene object", object.mesh().raw(), "mesh", mesh_limit)?;
            require_handle(
                "scene object",
                object.material().raw(),
                "material",
                material_limit,
            )?;
        }
        self.validate_mesh_scalar_channels()?;
        self.validate_terrain_materials(material_limit)?;
        if let Some(crate::scene::effects::SceneSky::DomeTexture { texture }) =
            self.effects.as_ref().map(SceneEffects::sky)
        {
            let texture_limit = table_limit(self.resources.textures().len(), "textures")?;
            require_handle("effects sky", texture.raw(), "texture", texture_limit)?;
        }
        self.validate_reducible()
    }

    fn validate_terrain_materials(&self, material_limit: u64) -> Result<(), SceneValidationError> {
        if let Some(terrain) = &self.terrain {
            for surface in terrain.surfaces() {
                let material = surface.material();
                require_handle(
                    "terrain surfaces",
                    material.raw(),
                    "material",
                    material_limit,
                )?;
                let description = &self.resources.materials()[material.raw() as usize];
                if matches!(description.alpha_mode(), SceneAlphaMode::Blend(_)) {
                    return Err(SceneValidationError::TerrainBlendMaterial { material });
                }
                if description.emission_color().is_some() {
                    return Err(SceneValidationError::UnsupportedInput {
                        part: "terrain material emission colour",
                    });
                }
                if terrain.layered_source().is_none() {
                    description.require_default_channels("terrain palette")?;
                }
            }
        }
        Ok(())
    }
}

/// Converts one table length to an exclusive `u64` bound.
fn table_limit(len: usize, resource: &'static str) -> Result<u64, SceneValidationError> {
    u64::try_from(len).map_err(|_| SceneValidationError::ArithmeticOverflow { part: resource })
}

/// Requires one dense handle value to address its table.
fn require_handle(
    part: &'static str,
    handle: u32,
    resource: &'static str,
    limit: u64,
) -> Result<(), SceneValidationError> {
    if u64::from(handle) < limit {
        Ok(())
    } else {
        Err(SceneValidationError::HandleOutOfRange {
            part,
            resource,
            handle,
            limit,
        })
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

mod wind_field;
pub use wind_field::{ScenePlanarWindField, SceneStaticWindModifier};
mod terrain_streaming;
pub use terrain_streaming::TerrainStreamingPolicy;

mod local_lights;
#[cfg(test)]
mod local_lights_tests;
pub use local_lights::{
    MAXIMUM_LOCAL_LIGHT_ANGULAR_MICRO, MAXIMUM_LOCAL_LIGHT_DECAY_MICRO,
    MAXIMUM_LOCAL_LIGHT_INTENSITY_MICRO, MAXIMUM_LOCAL_LIGHT_POSITION_MM,
    MAXIMUM_LOCAL_LIGHT_RANGE_MM, MAXIMUM_LOCAL_LIGHT_SPECULAR_MICRO, MAXIMUM_LOCAL_LIGHTS,
    SceneLocalLight, SceneLocalLightKind, SceneLocalLightParts, SceneLocalLights, SceneSpotCone,
};
