//! The environment shader and the names the pipelines bind it by.
//!
//! The source is embedded rather than loaded, which is what keeps this crate
//! pathless: a shader read from disk at run time would reintroduce exactly the
//! file resolution the render scene exists to avoid, and would let a build ship
//! without the shader it needs.

// shader/lighting.wgsl carries the frame uniform and the reflectance model and
// is prepended to both sources below. It is composed at compile time rather than
// duplicated into each because terrain and the props standing on it must resolve
// the same surface to the same colour under the same light; a divergence there
// would not read as a shading fault, it would read as terrain being the wrong
// material. concat! keeps this a compile-time constant, so nothing here can
// reach the filesystem.

// Expand shared evaluation tails without changing the forward shader source;
// preparation wrappers change rendered bytes on Metal.
macro_rules! environment_wgsl {
    ($prefix:literal) => {
        concat!(
            include_str!(concat!($prefix, "normal_forward.wgsl")),
            include_str!(concat!($prefix, "normal_sample.wgsl")),
            include_str!(concat!($prefix, "local_lights.wgsl")),
            include_str!(concat!($prefix, "environment.wgsl")),
            include_str!(concat!($prefix, "forward_cards.wgsl")),
            "\n",
        )
    };
}
macro_rules! decals_wgsl {
    ($prefix:literal) => {
        concat!(
            include_str!(concat!($prefix, "decals.wgsl")),
            include_str!(concat!($prefix, "decals_sample.wgsl")),
        )
    };
}
macro_rules! impostor_wgsl {
    ($prefix:literal) => {
        concat!(
            include_str!(concat!($prefix, "impostor.wgsl")),
            include_str!(concat!($prefix, "surface_sample.wgsl")),
            include_str!(concat!($prefix, "impostor_end.wgsl")),
        )
    };
}
pub(crate) use {decals_wgsl, environment_wgsl, impostor_wgsl};

/// WGSL source for governed environment geometry.
pub const ENVIRONMENT_WGSL: &str = concat!(
    worldrunner_render_lighting::lighting_wgsl!(),
    worldrunner_render_post::post_wgsl!(),
    include_str!("shader/lighting.wgsl"),
    include_str!("shader/ambient_visibility.wgsl"),
    decals_wgsl!("shader/"),
    include_str!("shader/camera_rays.wgsl"),
    include_str!("shader/unshadowed.wgsl"),
    include_str!("shader/geometry.wgsl"),
    include_str!("shader/foliage.wgsl"),
    impostor_wgsl!("shader/"),
    environment_wgsl!("shader/")
);

/// WGSL source for the per-fragment terrain splat blend.
pub const TERRAIN_WGSL: &str = concat!(
    worldrunner_render_lighting::lighting_wgsl!(),
    worldrunner_render_post::post_wgsl!(),
    include_str!("shader/lighting.wgsl"),
    include_str!("shader/ambient_visibility.wgsl"),
    decals_wgsl!("shader/"),
    include_str!("shader/camera_rays.wgsl"),
    include_str!("shader/unshadowed.wgsl"),
    include_str!("shader/local_lights.wgsl"),
    include_str!("shader/terrain.wgsl")
);

/// Vertex entry point for the terrain pipeline.
pub const TERRAIN_VERTEX_ENTRY_POINT: &str = "vs_terrain";

/// Fragment entry point for the terrain pipeline.
pub const TERRAIN_FRAGMENT_ENTRY_POINT: &str = "fs_terrain";

/// Vertex entry point shared by every pipeline variant.
pub const VERTEX_ENTRY_POINT: &str = "vs_main";

/// Fragment entry point for materials that cover every fragment they touch.
pub const OPAQUE_ENTRY_POINT: &str = "fs_opaque";

/// Fragment entry point for materials that cut fragments out by alpha.
pub const MASKED_ENTRY_POINT: &str = "fs_masked";

/// Bit marking a material that supplies a normal map.
pub const FLAG_NORMAL: u32 = 1;

/// Bit marking a material that supplies a packed roughness/metalness map.
pub const FLAG_ROUGH_METAL: u32 = 2;

/// Bit marking a material that supplies an ambient occlusion map.
pub const FLAG_AMBIENT_OCCLUSION: u32 = 4;

/// Bit marking a material that supplies a self-illumination mask.
pub const FLAG_SELF_ILLUMINATION: u32 = 8;
pub const FLAG_EMISSION_COLOR: u32 = 16;
/// Bit marking a material shaded as Lambert with no specular term.
pub const FLAG_SPECULAR_DISABLED: u32 = 32;
/// The material sets its own dielectric specular level, carried in the bits from
/// [`SPECULAR_SHIFT`] up as Godot `SPECULAR` micro units (at most 1,000,000 < 2^20).
pub const FLAG_DIELECTRIC_SPECULAR: u32 = 64;
pub const SPECULAR_SHIFT: u32 = 12;
/// Bit marking a material whose direct diffuse lobe is Burley's (Godot `diffuse_burley`).
pub const FLAG_BURLEY_DIFFUSE: u32 = 128;
/// Bit marking a material whose direct diffuse lobe is Lambert's (Godot `diffuse_lambert`).
pub const FLAG_LAMBERT_DIFFUSE: u32 = 256;

/// Returns the fragment entry point a pipeline variant must bind.
#[must_use]
pub const fn fragment_entry_point(masked: bool) -> &'static str {
    if masked {
        MASKED_ENTRY_POINT
    } else {
        OPAQUE_ENTRY_POINT
    }
}

/// The forward object and terrain WGSL sources one scene pipeline family is built from.
#[derive(Clone, Copy)]
pub(crate) struct ForwardSources<'a> {
    pub(crate) object: &'a str,
    pub(crate) terrain: &'a str,
}

impl ForwardSources<'static> {
    /// The environment object source and the terrain source before any rewrite.
    pub(crate) const STOCK: Self = Self {
        object: ENVIRONMENT_WGSL,
        terrain: TERRAIN_WGSL,
    };
}

/// Owned forward object and terrain sources, as a rewrite of [`ForwardSources`] produces them.
#[derive(Clone)]
pub(crate) struct ForwardSourceSet {
    pub(crate) object: String,
    pub(crate) terrain: String,
}

impl ForwardSourceSet {
    #[cfg(test)]
    pub(crate) fn as_sources(&self) -> ForwardSources<'_> {
        ForwardSources {
            object: &self.object,
            terrain: &self.terrain,
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod gpu_math_tests;

#[cfg(test)]
mod terrain_footprint_tests;

#[cfg(test)]
mod terrain_plane_tests;

#[cfg(test)]
mod terrain_cell_tests;

#[cfg(test)]
mod foliage_tests;

pub(crate) mod rewrite;
#[cfg(test)]
mod rewrite_tests;

#[cfg(test)]
mod foliage_reference_tests;

#[cfg(test)]
mod foliage_model_tests;

#[cfg(test)]
mod foliage_bend_port_tests;

#[cfg(test)]
mod impostor_tests;

#[cfg(test)]
mod gpu_math_bindings;

#[cfg(test)]
mod policy_tests;

#[cfg(test)]
pub(crate) mod surface_policy_tests;

#[cfg(test)]
mod decal_tests;

#[cfg(test)]
mod lighting_terms_tests;

#[cfg(test)]
mod lambert_lighting_tests;

#[cfg(test)]
mod burley_lighting_tests;

#[cfg(test)]
mod lambert_diffuse_lighting_tests;

#[cfg(test)]
mod impostor_uniformity_tests;

#[cfg(test)]
pub(crate) mod geometry_test_sources;

#[cfg(test)]
pub(crate) mod impostor_cost_tests;

#[cfg(test)]
mod terrain_determinism_tests;

#[cfg(test)]
mod invariance_tests;

#[cfg(test)]
mod pipeline_invariance_tests;

#[cfg(test)]
mod position_dependencies;

#[cfg(test)]
mod shadow_uniformity_tests;

#[cfg(test)]
mod skinning_tests;

#[cfg(test)]
mod contour_tests;
