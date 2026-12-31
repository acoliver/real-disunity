//! GPU-free, immutable, wholly owned CPU render scenes.
//!
//! [`RenderScene`] and its parts validate geometry, materials, textures, effects
//! and terrain without a renderer or GPU dependency. Format-specific loading
//! is opt-in via the `gltf` feature.

#[cfg(feature = "gltf")]
pub mod gltf;
pub mod picking;
pub use picking::ObjectId;
pub use picking::PickHit;
pub use picking::{PickIndex, PickTables, PickWork};
pub mod post;
mod scene;
pub mod world_procedural;
pub mod world_schema;

pub use scene::BillboardPolicy;
pub use scene::DEFAULT_TAA_CLIP_SCALE_MICRO;
pub use scene::DIRECTION_MICRO_SCALE;
pub use scene::EFFECTS_MICRO_SCALE;
pub use scene::MATERIAL_MICRO_SCALE;
pub use scene::MAXIMUM_SUN_IRRADIANCE_MICRO;
pub use scene::MAXIMUM_TAA_CLIP_SCALE_MICRO;
pub use scene::MINIMUM_TAA_CLIP_SCALE_MICRO;
pub use scene::MaterialHandle;
pub use scene::MeshHandle;
pub use scene::ROTATION_MICRO_SCALE;
pub use scene::RenderScene;
pub use scene::SceneAffineMatrix;
pub use scene::SceneAmbient;
pub use scene::SceneAntiAlias;
pub use scene::SceneAppend;
pub use scene::SceneCamera;
pub use scene::SceneColor;
pub use scene::SceneColorGrading;
pub use scene::SceneContourBlend;
pub use scene::SceneContourFill;
pub use scene::SceneContourStyle;
pub use scene::SceneContours;
pub use scene::SceneCubeDescriptor;
pub use scene::SceneDdsDescriptor;
pub use scene::SceneDdsFormat;
pub use scene::SceneDirection;
pub use scene::SceneDownsampleRounding;
pub use scene::SceneEffects;
pub use scene::SceneEffectsParts;
pub use scene::SceneEmissionColor;
pub use scene::SceneGeometry;
pub use scene::SceneMaterial;
pub use scene::SceneMaterialChannels;
pub use scene::SceneMaterialParts;
pub use scene::SceneMesh;
pub use scene::SceneMeshLod;
pub use scene::SceneObject;
pub use scene::SceneParts;
pub use scene::ScenePostStage;
pub use scene::SceneReplacements;
pub use scene::SceneResources;
pub use scene::SceneRotation;
pub use scene::SceneShadowCascades;
pub use scene::SceneShadowFilter;
pub use scene::SceneShadowSampling;
pub use scene::SceneSkeleton;
pub use scene::SceneSkinInfluence;
pub use scene::SceneSkinPose;
pub use scene::SceneSky;
pub use scene::SceneSsao;
pub use scene::SceneSsaoDepthFootprint;
pub use scene::SceneSsaoFilter;
pub use scene::SceneSsaoKernel;
pub use scene::SceneSsaoReceiver;
pub use scene::SceneSsr;
pub use scene::SceneSsrComposition;
pub use scene::SceneSsrGridDomain;
pub use scene::SceneSsrHitFacing;
pub use scene::SceneSsrLodMapping;
pub use scene::SceneSsrPassBehind;
pub use scene::SceneSsrPyramid;
pub use scene::SceneSsrTraversal;
pub use scene::SceneSun;
pub use scene::SceneSurfaceShading;
pub use scene::SceneTerrain;
pub use scene::SceneTerrainAppearance;
pub use scene::SceneTerrainParts;
pub use scene::SceneTerrainSurface;
pub use scene::SceneTexelDescriptor;
pub use scene::SceneTexture;
pub use scene::SceneTextureDescriptor;
pub use scene::SceneTransform;
pub use scene::SceneValidationError;
pub use scene::SceneVertex;
pub use scene::SceneWaterBody;
pub use scene::SceneWaterSurface;
pub use scene::SkeletonHandle;
pub use scene::SkinPoseHandle;
pub use scene::TerrainLodPolicy;
pub use scene::TerrainPageLayout;
pub use scene::TerrainPagePolicy;
pub use scene::TerrainPageSettings;
pub use scene::TerrainPageSettingsError;
pub use scene::TerrainPageSettingsParts;
pub use scene::TerrainStreamingPolicy;
pub use scene::TexelFormat;
pub use scene::TextureAnisotropy;
pub use scene::TextureChannel;
pub use scene::TextureColorSpace;
pub use scene::TextureEncoding;
pub use scene::TextureFilter;
pub use scene::TextureHandle;
pub use scene::TextureSampler;
pub use scene::TextureWrap;
pub use scene::{
    AttributeFormat, DeclaredAttribute, DeclaredFormatId, DeclaredVertexFormat, DeclaredVertices,
};
pub use scene::{SceneAlphaMode, SceneBlend, SceneBlendKind, SceneBlendSortKey};

pub use scene::SceneSmaaEdgeDetection;
pub use scene::SceneSmaaPreset;
pub use scene::SceneSmaaSettings;

pub use scene::SceneAdaptiveExposure;
pub use scene::SceneBloom;
pub use scene::SceneBloomLevelSelection;
pub use scene::SceneBloomRecipe;
pub use scene::SceneBloomReduction;
pub use scene::SceneBloomTerminal;
pub use scene::SceneBloomTintPass;
pub use scene::SceneBrightCurve;
pub use scene::SceneBrightExtraction;
pub use scene::SceneDisplayGrading;
pub use scene::SceneExposureAdaptation;
pub use scene::SceneFxaaKernel;
pub use scene::SceneFxaaLuminance;
pub use scene::SceneFxaaQuality;
pub use scene::SceneGaussianKernelRule;
pub use scene::SceneGaussianLevel;
pub use scene::SceneHdrPost;
pub use scene::ScenePercentileExposure;
pub use scene::SceneToneCurveBright;
pub use scene::SceneToneMap;
pub use scene::SceneVignette;

pub use scene::SceneAmbientOcclusion;
pub use scene::SceneAtlasSampling;
pub use scene::SceneCard;
pub use scene::SceneFadeBand;
pub use scene::SceneFadeCoverage;
pub use scene::SceneFadeDirection;
pub use scene::SceneFadeQuantization;
pub use scene::SceneFadeReference;
pub use scene::SceneFoldSampling;
pub use scene::SceneImpostor;
pub use scene::SceneImpostorChannels;
pub use scene::SceneImpostorLayout;
pub use scene::SceneLayerBlend;
pub use scene::SceneLayerMode;
pub use scene::SceneMaterialFeatures;
pub use scene::SceneNormalEncoding;
pub use scene::SceneNormalY;
pub use scene::SceneTerrainContact;
pub use scene::SceneTint;
pub use scene::SceneTranslucency;
pub use scene::SceneTranslucencyParts;
pub use scene::SceneWind;
pub use scene::SceneWindArc;
pub use scene::SceneWindBand;
pub use scene::SceneWindPhase;
pub use scene::threshold_texels;
pub use scene::{SceneFoliageWind, SceneFoliageWindShape};

pub use scene::SceneWaterEnvironment;
pub use scene::SceneWaterFlowCoordinates;
pub use scene::SceneWaterOptics;
pub use scene::SceneWaterSeedCoordinates;
pub use scene::SceneWaterSeedSampling;
pub use scene::SceneWaterSettings;
pub use scene::SceneWaterShadowFilter;
pub use scene::SceneWaterShadowOffset;
pub use scene::SceneWaterShadowResponse;
pub use scene::SceneWaterShoreline;
pub use scene::SceneWaterSunDisk;
pub use scene::SceneWaterTint;
pub use scene::SceneWaterWind;
pub use scene::SceneWaterZeroFrequency;

#[cfg(feature = "simulation")]
pub mod simulation;

pub use scene::SceneAtmosphere;
pub use scene::SceneBackgroundDepthPolicy;
pub use scene::SceneCelestialComposition;
pub use scene::SceneCelestialDisc;
pub use scene::SceneCelestialLighting;
pub use scene::SceneCelestialMesh;
pub use scene::SceneFogDensity;
pub use scene::SceneFogDensityPolicy;
pub use scene::SceneHeightFog;
pub use scene::SceneScattering;
pub use scene::SceneScatteringFormat;
pub use scene::SceneScatteringModel;
pub use scene::SceneSpecularCube;
pub use worldrunner_material::BuiltinMaterial;

pub use scene::SceneDiffuseEnvironment;
pub use scene::SceneDirectDiffuse;
pub use scene::SceneRoughnessRemap;
pub use scene::SceneSh9;
pub use scene::SceneSpecularConvention;
pub use scene::SceneSpecularOcclusion;
pub use scene::SceneSpecularVisibility;
pub use scene::SceneSurfaceDisk;

pub use scene::SceneDepthAdoption;
pub use scene::SceneDepthFitting;
pub use scene::SceneDepthMinimumSpan;
pub use scene::SceneDepthSplits;
pub use scene::SceneLodMaterialSlot;

pub use scene::TerrainColorization;
pub use scene::TerrainColorizationChannels;
pub use scene::TerrainLayer;
pub use scene::TerrainLayeredLayout;
pub use scene::TerrainLayeredSource;
pub use scene::TerrainSplatFilter;
pub use scene::TerrainTypeGrid;

pub use scene::ScenePlanarWindField;
pub use scene::SceneStaticWindModifier;

pub use scene::TerrainLayerChannel;
pub use scene::TerrainLayerChannelMap;
pub use scene::TerrainLayerTexture;

pub use scene::SceneDecal;
pub use scene::SceneDecalAlphaMode;
pub use scene::SceneDecalAngle;
pub use scene::SceneDecalAxis;
pub use scene::SceneDecalColorModifier;
pub use scene::SceneDecalMapping;
pub use scene::SceneDecalNormalFrame;
pub use scene::SceneDecalReceivers;
pub use scene::SceneDecalWriteMask;

pub use scene::SceneEnvironment;
pub use scene::SceneEnvironmentConsumers;
pub use scene::SceneSpecularCubeFormat;
pub use scene::SceneSpecularPreparation;

pub use scene::{
    MAXIMUM_LOCAL_LIGHT_ANGULAR_MICRO, MAXIMUM_LOCAL_LIGHT_DECAY_MICRO,
    MAXIMUM_LOCAL_LIGHT_INTENSITY_MICRO, MAXIMUM_LOCAL_LIGHT_POSITION_MM,
    MAXIMUM_LOCAL_LIGHT_RANGE_MM, MAXIMUM_LOCAL_LIGHT_SPECULAR_MICRO, MAXIMUM_LOCAL_LIGHTS,
    SceneLocalLight, SceneLocalLightKind, SceneLocalLightParts, SceneLocalLights, SceneSpotCone,
};
