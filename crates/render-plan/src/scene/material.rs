//! Stock scene material, its channels and authored controls.

use super::{SceneEmissionColor, SceneValidationError, TextureHandle};

/// Micro-unit scale shared by explicit material scalar properties.
pub const MATERIAL_MICRO_SCALE: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneAlphaMode {
    /// Every texel is fully covered; the alpha channel carries no coverage.
    Opaque,
    /// Texels below `cutoff_micro` alpha are discarded outright.
    Mask {
        /// The exact discard threshold in micro-units of unit alpha.
        cutoff_micro: u32,
    },
    /// Composites the lit surface after the opaque passes.
    Blend(super::SceneBlend),
}

impl SceneAlphaMode {
    /// Validates the masked cutoff lies in the closed unit interval.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] when a cutoff exceeds unit alpha.
    pub fn validate(&self) -> Result<(), SceneValidationError> {
        match *self {
            Self::Opaque | Self::Blend(_) => Ok(()),
            Self::Mask { cutoff_micro } => {
                require_unit_range("material alpha cutoff_micro", u64::from(cutoff_micro))
            }
        }
    }
}

/// The exact material state adopted by [`SceneMaterial::new`].
///
/// The channels are carried as a parts struct because the renderer-domain
/// material addresses five texture channels alongside its scalar and coverage
/// state, which is more positional arguments than a call site can keep honest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneMaterialParts {
    /// The mandatory albedo texture handle.
    pub albedo: TextureHandle,
    /// The optional tangent-space normal map.
    pub normal: Option<TextureHandle>,
    /// The optional packed roughness/metallic map.
    pub roughness_metallic: Option<TextureHandle>,
    /// The optional baked ambient-occlusion map.
    pub ambient_occlusion: Option<TextureHandle>,
    /// The optional self-illumination map.
    pub self_illumination: Option<TextureHandle>,
    /// The roughness scalar in micro-units, multiplying any sampled roughness.
    pub roughness_micro: u32,
    /// The metalness scalar in micro-units, multiplying any sampled metalness.
    pub metalness_micro: u32,
    /// How per-texel coverage is resolved.
    pub alpha_mode: SceneAlphaMode,
    /// Whether back faces are drawn as well as front faces.
    pub double_sided: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneMaterial {
    pub(super) channels: super::SceneMaterialChannels,
    anisotropy: super::TextureAnisotropy,
    alpha_to_coverage: bool,
    fade_direction: super::SceneFadeDirection,
    fade_reference: Option<super::SceneFadeReference>,
    fade_coverage: super::SceneFadeCoverage,
    fade_quantization: super::SceneFadeQuantization,
    impostor: Option<super::SceneImpostor>,
    normal_encoding: super::SceneNormalEncoding,
    normal_y: super::SceneNormalY,
    normal_scale_micro: u32,
    alpha_factor_micro: u32,
    translucency_micro: u32,
    surface_shading: super::SceneSurfaceShading,
    specular_micro: u32,
    terrain_contact: Option<super::SceneTerrainContact>,
    features: Option<super::SceneMaterialFeatures>,
    emission_color: Option<SceneEmissionColor>,
    albedo: TextureHandle,
    normal: Option<TextureHandle>,
    roughness_metallic: Option<TextureHandle>,
    ambient_occlusion: Option<TextureHandle>,
    self_illumination: Option<TextureHandle>,
    roughness_micro: u32,
    metalness_micro: u32,
    alpha_mode: SceneAlphaMode,
    double_sided: bool,
}

impl SceneMaterial {
    /// Selects the maximum anisotropic footprint ratio for all resident material maps.
    /// Defaults to one. Filters remain linear with repeat wrapping at every level.
    #[must_use]
    pub const fn with_anisotropy(mut self, value: super::TextureAnisotropy) -> Self {
        self.anisotropy = value;
        self
    }
    pub const fn anisotropy(&self) -> super::TextureAnisotropy {
        self.anisotropy
    }

    /// Enables sample coverage for masked materials. Ignored by single-sample
    /// passes and shadow casters, which keep the hard cutoff. Defaults to false.
    pub fn with_alpha_to_coverage(mut self, enabled: bool) -> Result<Self, SceneValidationError> {
        if enabled && !matches!(self.alpha_mode, SceneAlphaMode::Mask { .. }) {
            return Err(SceneValidationError::UnsupportedInput {
                part: "alpha-to-coverage requires a masked material",
            });
        }
        self.alpha_to_coverage = enabled;
        Ok(self)
    }
    pub const fn alpha_to_coverage(&self) -> bool {
        self.alpha_to_coverage
    }

    #[must_use]
    pub const fn with_fade_direction(mut self, direction: super::SceneFadeDirection) -> Self {
        self.fade_direction = direction;
        self
    }
    pub const fn fade_direction(&self) -> super::SceneFadeDirection {
        self.fade_direction
    }
    #[must_use]
    pub const fn with_fade_reference(mut self, reference: super::SceneFadeReference) -> Self {
        self.fade_reference = Some(reference);
        self
    }
    pub const fn fade_reference(&self) -> Option<super::SceneFadeReference> {
        self.fade_reference
    }

    #[must_use]
    pub const fn with_fade_coverage(mut self, policy: super::SceneFadeCoverage) -> Self {
        self.fade_coverage = policy;
        self
    }
    pub const fn fade_coverage(&self) -> super::SceneFadeCoverage {
        self.fade_coverage
    }
    #[must_use]
    pub const fn with_fade_quantization(mut self, policy: super::SceneFadeQuantization) -> Self {
        self.fade_quantization = policy;
        self
    }
    pub const fn fade_quantization(&self) -> super::SceneFadeQuantization {
        self.fade_quantization
    }

    /// Multiplies filtered albedo alpha before coverage and blending, in millionths.
    /// The default is one; values outside `0..=1_000_000` are rejected.
    pub fn with_alpha_factor(mut self, micro: u32) -> Result<Self, SceneValidationError> {
        require_unit_range("material alpha factor", u64::from(micro))?;
        self.alpha_factor_micro = micro;
        Ok(self)
    }
    pub const fn alpha_factor_micro(&self) -> u32 {
        self.alpha_factor_micro
    }

    /// Enables multi-view sampling on billboard geometry only.
    #[must_use]
    pub const fn with_impostor(mut self, value: super::SceneImpostor) -> Self {
        self.impostor = Some(value);
        self
    }
    pub const fn impostor(&self) -> Option<super::SceneImpostor> {
        self.impostor
    }

    /// Selects normal channels and the source green-axis convention.
    #[must_use]
    pub const fn with_normal_encoding(
        mut self,
        encoding: super::SceneNormalEncoding,
        y: super::SceneNormalY,
    ) -> Self {
        self.normal_encoding = encoding;
        self.normal_y = y;
        self
    }
    pub const fn normal_encoding(&self) -> super::SceneNormalEncoding {
        self.normal_encoding
    }
    pub const fn normal_y(&self) -> super::SceneNormalY {
        self.normal_y
    }
    /// Scales tangent-space XY by a factor between zero and four, in millionths.
    pub fn with_normal_scale(mut self, micro: u32) -> Result<Self, SceneValidationError> {
        super::material_features::bounded("normal scale", micro, 4_000_000)?;
        self.normal_scale_micro = micro;
        Ok(self)
    }
    pub const fn normal_scale_micro(&self) -> u32 {
        self.normal_scale_micro
    }

    /// Reinterprets the metalness channel as a thin-surface mask.
    #[must_use]
    pub fn with_translucency_mask(mut self, value: super::SceneTranslucency) -> Self {
        let features = self.features.get_or_insert(super::SceneMaterialFeatures {
            tint: super::SceneTint::WHITE,
            ambient_occlusion: super::SceneAmbientOcclusion::UNOCCLUDED,
            wind: None,
            layer: None,
            translucency: None,
        });
        features.translucency = Some(value);
        self
    }
    pub fn translucency_mask(&self) -> Option<super::SceneTranslucency> {
        self.features.and_then(|features| features.translucency)
    }

    /// Fraction of backlighting transmitted through a thin surface.
    pub fn with_translucency(mut self, value: u32) -> Result<Self, SceneValidationError> {
        require_unit_range("foliage translucency", u64::from(value))?;
        self.translucency_micro = value;
        Ok(self)
    }
    pub const fn translucency_micro(&self) -> u32 {
        self.translucency_micro
    }
    #[must_use]
    pub const fn with_terrain_contact(mut self, value: super::SceneTerrainContact) -> Self {
        self.terrain_contact = Some(value);
        self
    }
    pub const fn terrain_contact(&self) -> Option<super::SceneTerrainContact> {
        self.terrain_contact
    }

    /// Selects the reflectance model. Defaults to [`super::SceneSurfaceShading::Standard`].
    #[must_use]
    pub const fn with_surface_shading(mut self, shading: super::SceneSurfaceShading) -> Self {
        self.surface_shading = shading;
        self
    }
    pub const fn surface_shading(&self) -> super::SceneSurfaceShading {
        self.surface_shading
    }

    /// Godot's `SPECULAR`, `0.5` unless a material says otherwise: the dielectric
    /// reflectance at normal incidence is `0.16 * specular^2`, so the default is the
    /// usual 4%.
    pub const DEFAULT_SPECULAR_MICRO: u32 = 500_000;

    /// Sets the dielectric specular level in micro units of Godot's `SPECULAR`
    /// (0 to 1). Metals still take their reflectance from the albedo.
    pub fn with_specular_micro(mut self, micro: u32) -> Result<Self, SceneValidationError> {
        require_unit_range("material specular", u64::from(micro))?;
        self.specular_micro = micro;
        Ok(self)
    }
    pub const fn specular_micro(&self) -> u32 {
        self.specular_micro
    }

    /// Attaches typed inputs without changing any base material channel.
    pub fn with_features(
        mut self,
        features: super::SceneMaterialFeatures,
    ) -> Result<Self, SceneValidationError> {
        self.features = Some(features);
        Ok(self)
    }
    pub const fn features(&self) -> Option<&super::SceneMaterialFeatures> {
        self.features.as_ref()
    }

    /// Adopts the exact material state after validating scalar ranges.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] when a scalar property leaves
    /// `0..=1_000_000`.
    pub fn new(parts: SceneMaterialParts) -> Result<Self, SceneValidationError> {
        require_unit_range("material roughness_micro", u64::from(parts.roughness_micro))?;
        require_unit_range("material metalness_micro", u64::from(parts.metalness_micro))?;
        parts.alpha_mode.validate()?;
        Ok(Self {
            channels: super::SceneMaterialChannels::default(),
            anisotropy: super::TextureAnisotropy::default(),
            alpha_to_coverage: false,
            fade_direction: super::SceneFadeDirection::Inclusive,
            fade_reference: None,
            fade_coverage: super::SceneFadeCoverage::Hashed,
            fade_quantization: super::SceneFadeQuantization::Continuous,
            impostor: None,
            normal_encoding: super::SceneNormalEncoding::TwoChannelXy,
            normal_y: super::SceneNormalY::Up,
            normal_scale_micro: 1_000_000,
            alpha_factor_micro: 1_000_000,
            translucency_micro: 0,
            surface_shading: super::SceneSurfaceShading::default(),
            specular_micro: Self::DEFAULT_SPECULAR_MICRO,
            terrain_contact: None,
            features: None,
            emission_color: None,
            albedo: parts.albedo,
            normal: parts.normal,
            roughness_metallic: parts.roughness_metallic,
            ambient_occlusion: parts.ambient_occlusion,
            self_illumination: parts.self_illumination,
            roughness_micro: parts.roughness_micro,
            metalness_micro: parts.metalness_micro,
            alpha_mode: parts.alpha_mode,
            double_sided: parts.double_sided,
        })
    }

    /// Maps the five stock texture handles while preserving all other material state.
    ///
    /// Additional texture features are not remapped by this method.
    ///
    /// # Errors
    ///
    /// Returns the first error produced while mapping a stock texture handle.
    pub fn try_map_stock_textures<E>(
        mut self,
        mut map: impl FnMut(TextureHandle) -> Result<TextureHandle, E>,
    ) -> Result<Self, E> {
        self.albedo = map(self.albedo)?;
        self.normal = self.normal.map(&mut map).transpose()?;
        self.roughness_metallic = self.roughness_metallic.map(&mut map).transpose()?;
        self.ambient_occlusion = self.ambient_occlusion.map(&mut map).transpose()?;
        self.self_illumination = self.self_illumination.map(&mut map).transpose()?;
        Ok(self)
    }

    /// Returns the mandatory albedo texture handle.
    #[must_use]
    pub const fn albedo(&self) -> TextureHandle {
        self.albedo
    }

    /// Returns the optional normal-map texture handle.
    #[must_use]
    pub const fn normal(&self) -> Option<TextureHandle> {
        self.normal
    }

    /// Returns the optional packed roughness/metallic texture handle.
    #[must_use]
    pub const fn roughness_metallic(&self) -> Option<TextureHandle> {
        self.roughness_metallic
    }

    /// Returns the optional baked ambient-occlusion texture handle.
    #[must_use]
    pub const fn ambient_occlusion(&self) -> Option<TextureHandle> {
        self.ambient_occlusion
    }

    /// Returns the optional self-illumination texture handle.
    #[must_use]
    pub const fn self_illumination(&self) -> Option<TextureHandle> {
        self.self_illumination
    }

    /// Replaces the albedo multiplier on self-illumination with a linear RGB colour.
    /// When neither a separate map nor a packed emission lane supplies the mask,
    /// the colour emits at constant intensity.
    #[must_use]
    pub const fn with_emission_color(mut self, color: SceneEmissionColor) -> Self {
        self.emission_color = Some(color);
        self
    }

    /// Clears the independent emission colour, restoring albedo modulation by the mask.
    /// Unlike an explicit black colour, this leaves masked self-illumination active.
    #[must_use]
    pub const fn without_emission_color(mut self) -> Self {
        self.emission_color = None;
        self
    }

    /// Returns the independent emission colour, if set.
    pub const fn emission_color(&self) -> Option<SceneEmissionColor> {
        self.emission_color
    }

    /// Returns the roughness scalar in micro-units.
    #[must_use]
    pub const fn roughness_micro(&self) -> u32 {
        self.roughness_micro
    }

    /// Returns the metalness scalar in micro-units.
    #[must_use]
    pub const fn metalness_micro(&self) -> u32 {
        self.metalness_micro
    }

    /// Returns how per-texel coverage is resolved.
    #[must_use]
    pub const fn alpha_mode(&self) -> SceneAlphaMode {
        self.alpha_mode
    }

    /// Returns whether back faces are drawn as well as front faces.
    #[must_use]
    pub const fn double_sided(&self) -> bool {
        self.double_sided
    }
}

/// Requires one scalar to lie in the closed micro-unit interval.
fn require_unit_range(part: &'static str, observed: u64) -> Result<(), SceneValidationError> {
    if observed > MATERIAL_MICRO_SCALE {
        return Err(SceneValidationError::RangeViolation {
            part,
            minimum: 0,
            maximum: MATERIAL_MICRO_SCALE,
            observed,
        });
    }
    Ok(())
}
