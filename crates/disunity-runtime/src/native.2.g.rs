// Generated from disunity-ffi ABI definitions. Do not edit.

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunitySampler {
    /// Starts at 1 when the texture is first stored and rises each time a write changes a value.
    pub generation: u64,
    pub wrap_u: u32,
    pub wrap_v: u32,
    pub wrap_w: u32,
    pub filter: u32,
    pub aniso_level: u32,
    pub present: u32,
    pub changed: u32,
    pub mip_bias: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityMeshInfo {
    pub identity: u64,
    /// Starts at 1 and rises by one each time the identity is stored again.
    pub generation: u64,
    /// Zero when a read names an identity nothing stored.
    pub present: u32,
    /// Nonzero when the stored generation is newer than the one the read passed.
    pub changed: u32,
    /// Nonzero when the read copied the buffers.
    pub copied: u32,
    pub channels: u32,
    pub vertex_count: u32,
    pub index_count: u32,
    pub submesh_count: u32,
    pub left_out: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityMeshVertex {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub nx: f32,
    pub ny: f32,
    pub nz: f32,
    pub u: f32,
    pub v: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityMeshSubMesh {
    pub slot: u32,
    pub first_index: u32,
    pub index_count: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityMeshChannelsInfo {
    pub identity: u64,
    /// The generation of the fixed mesh the channels were stored for, or one more than the held
    /// channels' when they are stored again without the fixed mesh changing.
    pub generation: u64,
    /// Zero when a read names an identity with no stored channels.
    pub present: u32,
    /// Nonzero when the stored generation is newer than the one the read passed.
    pub changed: u32,
    /// Nonzero when the read copied the buffers.
    pub copied: u32,
    pub vertex_count: u32,
    pub channel_count: u32,
    pub float_count: u32,
    pub index_count: u32,
    pub range_count: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityMeshChannel {
    pub number: u32,
    pub dimension: u32,
    pub offset: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityMeshRange {
    pub start: u32,
    pub count: u32,
    pub base_vertex: u32,
    pub topology: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityFaceInfo {
    pub face_index: u32,
    pub units_per_em: u32,
    pub point_size: f32,
    pub scale: f32,
    pub line_height: f32,
    pub ascent_line: f32,
    pub cap_line: f32,
    pub mean_line: f32,
    pub baseline: f32,
    pub descent_line: f32,
    pub superscript_offset: f32,
    pub superscript_size: f32,
    pub subscript_offset: f32,
    pub subscript_size: f32,
    pub underline_offset: f32,
    pub underline_thickness: f32,
    pub strikethrough_offset: f32,
    pub strikethrough_thickness: f32,
    pub tab_width: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityGlyphMetrics {
    pub width: f32,
    pub height: f32,
    pub bearing_x: f32,
    pub bearing_y: f32,
    pub advance: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityGlyphPair {
    pub first: u32,
    pub second: u32,
    pub x_advance: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityGlyphRender {
    pub glyph: u32,
    pub mode: u32,
    pub padding: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub atlas_width: u32,
    pub atlas_height: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityComputeShaderDesc {
    pub path_id: i64,
    pub name_length: u32,
    pub file_length: u32,
    pub kernel_count: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityComputeKernel {
    pub name_offset: u32,
    pub name_length: u32,
    pub size_x: u32,
    pub size_y: u32,
    pub size_z: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityComputeShaderInfo {
    pub path_id: i64,
    pub name_length: u32,
    pub file_length: u32,
    pub kernel_count: u32,
    pub text_length: u32,
    pub generation: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityComputeBufferDesc {
    pub count: u32,
    pub stride: u32,
    pub kind: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityComputeBufferInfo {
    pub count: u32,
    pub stride: u32,
    pub kind: u32,
    pub generation: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityComputeGlobalTexture {
    pub name_length: u32,
    pub global_length: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisunityEnvironment {
    pub ambient_set: u32,
    pub ambient_mode: u32,
    pub ambient_intensity: f32,
    pub reflection_set: u32,
    pub reflection_mode: u32,
    pub reflection_intensity: f32,
    pub custom_kind: u32,
    pub skybox_kind: u32,
    pub custom_texture: u64,
    pub skybox_texture: u64,
    pub ambient_sky: [f32; 4],
    pub ambient_equator: [f32; 4],
    pub ambient_ground: [f32; 4],
    pub ambient_flat: [f32; 4],
    pub ambient_probe: [f32; 27],
    pub padding: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityShaderInfo {
    pub path_id: i64,
    pub name_length: u32,
    pub file_length: u32,
    pub has_source: u32,
    pub text_capacity: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityActivePass {
    pub material: u64,
    pub pass: u32,
    pub active: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityMaterialInfo {
    pub shader: u64,
    pub render_queue: i32,
    pub keyword_count: u32,
    pub disabled_pass_count: u32,
    pub generation: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityRenderTexture {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub depth_bits: u32,
    pub mip_count: u32,
    pub srgb: u32,
    pub dimension: u32,
    pub volume_depth: u32,
    pub auto_generate_mips: u32,
    pub wrap_u: u32,
    pub wrap_v: u32,
    pub wrap_w: u32,
    pub filter: u32,
    pub aniso_level: u32,
    pub mip_bias: f32,
    pub depth_stencil_format: u32,
    pub generation: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityDrawBatch {
    pub mesh: u64,
    pub material: u64,
    pub buffer: u64,
    pub offset: u64,
    pub size: u64,
    pub submesh: u32,
    pub pass: i32,
    pub metadata_count: u32,
    pub names_len: u32,
    pub visible_count: u32,
    pub tags_len: u32,
    pub layer: u32,
    pub list: u64,
    pub split_visibility_mask: u32,
    pub flags: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityTargetRef {
    pub kind: u32,
    pub name_id: i32,
    pub render: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityOffscreenWork {
    pub kind: u32,
    pub camera: u64,
    pub target: u64,
    pub target_kind: u32,
    pub source_kind: u32,
    pub source: u64,
    pub material: u64,
    pub pass: i32,
    pub source_element: u32,
    pub source_mip: u32,
    pub target_element: u32,
    pub target_mip: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityTextureSlot {
    pub kind: u32,
    pub texture: u64,
    pub scale_x: f32,
    pub scale_y: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityPropertyRead {
    pub present: u32,
    pub float_value: f32,
    pub int_value: i32,
    pub vector_x: f32,
    pub vector_y: f32,
    pub vector_z: f32,
    pub vector_w: f32,
    pub texture_kind: u32,
    pub texture: u64,
    pub scale_x: f32,
    pub scale_y: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityDrawRendererList {
    pub cull: u64,
    pub override_material: u64,
    pub queue_min: i32,
    pub queue_max: i32,
    pub layer_mask: u32,
    pub rendering_layer_mask: u32,
    pub sorting: u32,
    pub per_object: u32,
    pub override_pass: i32,
    pub tags_len: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityShadowRendererList {
    pub sphere_x: f32,
    pub sphere_y: f32,
    pub sphere_z: f32,
    pub sphere_radius: f32,
    pub light_index: i32,
    pub plane_count: u32,
    pub objects_filter: u32,
    pub projection: u32,
    pub rendering_layer_test: u32,
    pub light_rendering_layers: u32,
    pub cull: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityShadowRequest {
    pub query: u32,
    pub light_kind: u32,
    pub light_range: f32,
    pub light_spot_angle: f32,
    pub camera_x: f32,
    pub camera_y: f32,
    pub camera_z: f32,
    pub shadow_distance: f32,
    pub culling_mask: u32,
    pub caster_count: u32,
    pub split_index: u32,
    pub split_count: u32,
    pub ratio_x: f32,
    pub ratio_y: f32,
    pub ratio_z: f32,
    pub resolution: u32,
    pub near_plane_offset: f32,
    pub face: u32,
    pub fov_bias: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityShadowCaster {
    pub renderer: u64,
    pub min_x: f32,
    pub min_y: f32,
    pub min_z: f32,
    pub max_x: f32,
    pub max_y: f32,
    pub max_z: f32,
    pub casting_mode: u32,
    pub layer: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityShadowResult {
    pub found: u32,
    pub plane_count: u32,
    pub min_x: f32,
    pub min_y: f32,
    pub min_z: f32,
    pub max_x: f32,
    pub max_y: f32,
    pub max_z: f32,
    pub sphere_x: f32,
    pub sphere_y: f32,
    pub sphere_z: f32,
    pub sphere_radius: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityShadowSource {
    pub renderer: u64,
    pub filter: u64,
    pub skin_mesh: u64,
    pub has_skin_bounds: u32,
    pub sprite_mode: u32,
    pub center_x: f32,
    pub center_y: f32,
    pub center_z: f32,
    pub extent_x: f32,
    pub extent_y: f32,
    pub extent_z: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityUiDraw {
    /// Low two bits: 0 quad graphic, 1 text, 2 triangle. Bit 2 enables scene-depth testing.
    pub kind: u32,
    pub hierarchy_order: u64,
    pub clip_x: u32,
    pub clip_y: u32,
    pub clip_width: u32,
    pub clip_height: u32,
    /// Top-row-origin UV pairs in corner order for triangles; zero for quad graphics and text.
    pub triangle_u0: f32,
    pub triangle_v0: f32,
    pub triangle_u1: f32,
    pub triangle_v1: f32,
    pub triangle_u2: f32,
    pub triangle_v2: f32,
    /// Zero for white corners, one for explicit linear RGBA in BL/BR/TR/TL order.
    pub corner_colors_present: u32,
    pub corner_0_r: f32,
    pub corner_0_g: f32,
    pub corner_0_b: f32,
    pub corner_0_a: f32,
    pub corner_1_r: f32,
    pub corner_1_g: f32,
    pub corner_1_b: f32,
    pub corner_1_a: f32,
    pub corner_2_r: f32,
    pub corner_2_g: f32,
    pub corner_2_b: f32,
    pub corner_2_a: f32,
    pub corner_3_r: f32,
    pub corner_3_g: f32,
    pub corner_3_b: f32,
    pub corner_3_a: f32,
    /// 0 ordinary coverage; 1 distance fill, 2 outline, 3 glow.
    pub distance_mode: u32,
    pub distance_spread: f32,
    pub distance_radius: f32,
    pub effect_r: f32,
    pub effect_g: f32,
    pub effect_b: f32,
    pub effect_a: f32,
    /// 0 when `DisunityQuad::texture` is a stored image identity (graphics) or a coverage index
    /// (text); 1 when it is a render texture id (`RenderTextureId::to_bits`).
    pub texture_kind: u32,
    /// GameObject layer of the root camera canvas; zero without a canvas camera.
    pub canvas_layer: u32,
    /// The world material of a graphic the game draws with its own shader, from
    /// `MaterialId::to_bits`; zero for the engine's look and for text.
    pub material: u64,
    /// The generation of that material's state; zero when `material` is zero.
    pub material_generation: u64,
    /// The canvas camera's native component identity; all zero for no camera.
    pub canvas_camera_world: u64,
    pub canvas_camera_slot: u32,
    pub canvas_camera_generation: u32,
    /// The texture coordinates the game set beyond `u` and `v` of the first set, at each corner
    /// in BL/BR/TR/TL order: the third and fourth components of the first set (`uv0_z`,
    /// `uv0_w`) and the four of the second (`uv1_*`). A triangle repeats its third corner.
    pub corner_0_uv0_z: f32,
    pub corner_0_uv0_w: f32,
    pub corner_0_uv1_x: f32,
    pub corner_0_uv1_y: f32,
    pub corner_0_uv1_z: f32,
    pub corner_0_uv1_w: f32,
    pub corner_1_uv0_z: f32,
    pub corner_1_uv0_w: f32,
    pub corner_1_uv1_x: f32,
    pub corner_1_uv1_y: f32,
    pub corner_1_uv1_z: f32,
    pub corner_1_uv1_w: f32,
    pub corner_2_uv0_z: f32,
    pub corner_2_uv0_w: f32,
    pub corner_2_uv1_x: f32,
    pub corner_2_uv1_y: f32,
    pub corner_2_uv1_z: f32,
    pub corner_2_uv1_w: f32,
    pub corner_3_uv0_z: f32,
    pub corner_3_uv0_w: f32,
    pub corner_3_uv1_x: f32,
    pub corner_3_uv1_y: f32,
    pub corner_3_uv1_z: f32,
    pub corner_3_uv1_w: f32,
    /// World units per viewport pixel of the canvas plane of a camera canvas draw (`2 *
    /// orthographic size / viewport height`); zero without a canvas camera.
    pub canvas_world_per_pixel: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityPrepareProfile {
    pub valid: u32,
    /// 0 full, 1 same, 2 changed (the world picture was extracted again), 3 ui (only the UI was).
    pub decision: u32,
    /// Feed rows since the supplied base, by kind. All zero when the base could not be used.
    pub feed_objects: u32,
    pub feed_transforms: u32,
    pub feed_renderers: u32,
    pub feed_lights: u32,
    pub feed_cameras: u32,
    pub feed_ui: u32,
    /// Nanoseconds in the world plan extraction.
    pub world_ns: u64,
    /// Nanoseconds preparing the UI (canvas orders, layout, text).
    pub ui_orders_ns: u64,
    /// Nanoseconds extracting mesh objects.
    pub meshes_ns: u64,
    /// Nanoseconds extracting lights and the shadow switch.
    pub lights_ns: u64,
    /// Nanoseconds composing the UI into the world plan.
    pub compose_ns: u64,
    /// Nanoseconds inside `ui_orders_ns` syncing the UI with the world's change log.
    pub ui_sync_ns: u64,
    /// Nanoseconds inside `ui_orders_ns` refreshing the changed canvas partitions.
    pub ui_refresh_ns: u64,
    /// Nanoseconds inside `ui_orders_ns` assembling the partitions into the frame.
    pub ui_assemble_ns: u64,
}
