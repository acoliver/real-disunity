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
    include_str!("shader/terrain_surface.wgsl"),
    include_str!("shader/terrain_material.wgsl"),
    include_str!("shader/terrain.wgsl")
);

/// The lighting the stock surface passes share, without any geometry or material of theirs:
/// `scene_surface_lighting`, `apply_height_fog` and `apply_exposure` over the frame uniform
/// `frame` at group 0, binding 0, unshadowed. A game pass appends its own entry points, binds
/// [`FrameCamera::uniform`](crate::compositor::FrameCamera::uniform) at group 0, binding 0, and
/// specializes with [`FrameCamera::lighting_constants`](crate::compositor::FrameCamera), so it
/// lights what it shades as the stock terrain lights its fragments.
pub const SCENE_LIGHTING_WGSL: &str = concat!(
    worldrunner_render_lighting::lighting_wgsl!(),
    worldrunner_render_post::post_wgsl!(),
    include_str!("shader/lighting.wgsl"),
    include_str!("shader/ambient_visibility.wgsl"),
    include_str!("shader/camera_rays.wgsl"),
    include_str!("shader/unshadowed.wgsl")
);

/// The terrain surface every terrain pass reads: the `Terrain` uniform at group 1, binding 0,
/// the plane data at group 1, binding 23, `world_to_grid`, and the normals the stock terrain
/// lights and shadows its fragments with, `terrain_pixel_normal` and `terrain_face_normal`, with
/// `terrain_skirt_axis` for a vertex. A game pass that draws the lent chunks binds
/// [`FrameTerrainSurface`](crate::compositor::FrameTerrainSurface) there and passes each chunk's
/// [`plane_index`](crate::draw::TerrainChunkDraw::plane_index).
pub const TERRAIN_SURFACE_WGSL: &str = include_str!("shader/terrain_surface.wgsl");

/// The stock terrain's material over [`TERRAIN_SURFACE_WGSL`]: the surface type grid, the
/// albedo, normal and roughness-metalness arrays and their sampler at group 1, bindings 1 to 5,
/// `terrain_quad_footprint`, the scene footprint of a pixel on a plane that the material
/// gradients use, and `blend_surfaces`, which blends the surfaces around a point with their
/// tint, rotation and UV scale as the stock terrain does for its fragments. It reads `frame`, so
/// a pass declares the frame uniform first, as [`SCENE_LIGHTING_WGSL`] does. A game binds
/// [`FrameTerrainMaterial`](crate::compositor::FrameTerrainMaterial) there.
pub const TERRAIN_MATERIAL_WGSL: &str = include_str!("shader/terrain_material.wgsl");

/// The scene's decal projection, `scene_project_decals`, over the decal block, arrays and
/// sampler of the frame group the stock surface passes bind at group 0, bindings 1 to 5. It reads
/// the `frame` uniform [`SCENE_LIGHTING_WGSL`] declares at binding 0.
pub const SCENE_DECALS_WGSL: &str = decals_wgsl!("shader/");

const SHADOWED_LIGHTING_WGSL: &str = concat!(
    worldrunner_render_shadow::shadow_wgsl!(),
    worldrunner_render_lighting::lighting_wgsl!(),
    worldrunner_render_post::post_wgsl!(),
    include_str!("shader/lighting.wgsl"),
    include_str!("shader/ambient_visibility.wgsl"),
    include_str!("shader/camera_rays.wgsl"),
    include_str!("shader/shadows.wgsl")
);

/// [`SCENE_LIGHTING_WGSL`] shadowed by the stock cascades as the stock terrain receivers are:
/// the game binds [`FrameShadows::uniform`](crate::compositor::FrameShadows::uniform),
/// [`FrameShadows::depth`](crate::compositor::FrameShadows::depth) and
/// [`FrameShadows::sampler`](crate::compositor::FrameShadows::sampler) at group 2, bindings 0
/// to 2. The receivers read the scene displacement to the next pixel along x and y from the
/// private `scene_receiver_dx` and `scene_receiver_dy`, which the caller sets before it lights a
/// point, with `scene_receiver_displacement(fragment, axis, plane)`: `fragment` is the point's
/// pixel centre, depth and the reciprocal of its clip `w`, and `plane` is the normal of the
/// triangle it lies on, as the stock terrain sets them for its fragments.
pub fn scene_shadowed_lighting_source() -> &'static str {
    static SOURCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SOURCE.get_or_init(|| {
        crate::scene_metadata::receiver::deferred_source(
            SHADOWED_LIGHTING_WGSL,
            include_str!("shader/terrain_material.wgsl"),
        )
    })
}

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

/// Returns the fragment entry point a pipeline variant must bind.
#[must_use]
pub const fn fragment_entry_point(masked: bool) -> &'static str {
    if masked {
        MASKED_ENTRY_POINT
    } else {
        OPAQUE_ENTRY_POINT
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
mod impostor_uniformity_tests;

#[cfg(test)]
pub(crate) mod geometry_test_sources;

#[cfg(test)]
pub(crate) mod impostor_cost_tests;

#[cfg(test)]
mod terrain_determinism_tests;

#[cfg(test)]
mod impostor_sampling_cost_tests;

#[cfg(test)]
mod invariance_tests;

#[cfg(test)]
mod pipeline_invariance_tests;

#[cfg(test)]
mod position_dependencies;
#[cfg(test)]
mod relief_dependencies;

#[cfg(test)]
mod shadow_uniformity_tests;

#[cfg(test)]
mod skinning_tests;

#[cfg(test)]
mod contour_tests;
