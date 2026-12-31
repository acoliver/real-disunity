//! Safe helpers for integration tests that need to drive a native ABI world.

use crate::{
    abi::{disunity_world_create, disunity_world_destroy},
    compute::{
        DisunityComputeBufferDesc, disunity_compute_buffer_create, disunity_compute_buffer_write,
    },
    graphics::{
        DisunityRenderTexture, disunity_material_create, disunity_render_texture_create,
        disunity_shader_create, disunity_shader_source_write,
    },
    graphics_batch::{DisunityDrawBatch, disunity_offscreen_draw_mesh_batch},
    graphics_commands::{
        DisunityTargetRef, disunity_offscreen_clear_render_target,
        disunity_offscreen_set_render_target,
    },
    graphics_context::{disunity_offscreen_draw_mesh, disunity_offscreen_set_view_projection},
    graphics_properties::disunity_shader_vector_write,
    graphics_readback::disunity_render_texture_read_pixels,
    mesh_channels::{
        DisunityMeshChannel, DisunityMeshChannelsInfo, DisunityMeshRange,
        disunity_mesh_channels_read, disunity_mesh_channels_store,
    },
    meshes::{DisunityMeshInfo, DisunityMeshSubMesh, DisunityMeshVertex, disunity_mesh_store},
};

/// A native world whose lifetime is bound to the guard.
pub struct TestWorld(u64);

impl TestWorld {
    /// Creates a native world.
    #[must_use]
    pub fn new() -> Self {
        let mut handle = 0;
        // SAFETY: `handle` points to writable storage for one world id.
        let result = unsafe { disunity_world_create(&mut handle) };
        assert_eq!(
            result.code, 0,
            "world creation failed with result {}",
            result.code
        );
        Self(handle)
    }

    /// The world's ABI handle, for APIs outside this test-support module.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.0
    }

    /// Creates a shader and its material, then initializes `_Tint`.
    pub fn shader_and_material(&self, source: &[u8]) -> u64 {
        let name = b"Versions";
        let name_len = u32::try_from(name.len()).expect("shader name length fits u32");
        let source_len = u32::try_from(source.len()).expect("shader source length fits u32");
        let mut shader = 0;
        // SAFETY: `name` and `source` are live slices matching their derived lengths; `shader` is writable.
        let result =
            unsafe { disunity_shader_create(self.0, name.as_ptr(), name_len, &raw mut shader) };
        assert_eq!(
            result.code, 0,
            "shader creation failed with result {}",
            result.code
        );
        // SAFETY: `source` is readable for its derived length.
        let result =
            unsafe { disunity_shader_source_write(self.0, shader, source.as_ptr(), source_len, 0) };
        assert_eq!(
            result.code, 0,
            "shader source write failed with result {}",
            result.code
        );
        let mut material = 0;
        // SAFETY: `material` is writable for one id.
        let result = unsafe { disunity_material_create(self.0, shader, &raw mut material) };
        assert_eq!(
            result.code, 0,
            "material creation failed with result {}",
            result.code
        );
        self.set_tint(material, [0.0, 0.0, 0.0, 1.0]);
        material
    }

    /// Sets the material's `_Tint` vector.
    pub fn set_tint(&self, material: u64, tint: [f32; 4]) {
        let name = b"_Tint";
        let length = u32::try_from(name.len()).expect("property name length fits u32");
        // SAFETY: Both slices are live and their lengths match the ABI's name and vector requirements.
        let result = unsafe {
            disunity_shader_vector_write(self.0, 0, material, name.as_ptr(), length, tint.as_ptr())
        };
        assert_eq!(
            result.code, 0,
            "tint write failed with result {}",
            result.code
        );
    }

    /// Creates and clears a render target, returning its id.
    pub fn target(&self, width: u32, height: u32) -> u64 {
        let desc = DisunityRenderTexture {
            width,
            height,
            format: 8,
            mip_count: 1,
            dimension: 2,
            volume_depth: 1,
            ..Default::default()
        };
        let mut id = 0;
        // SAFETY: `desc` is a live input record and `id` is writable output storage.
        let result =
            unsafe { disunity_render_texture_create(self.0, &raw const desc, &raw mut id) };
        assert_eq!(
            result.code, 0,
            "render target creation failed with result {}",
            result.code
        );
        let target = DisunityTargetRef {
            kind: 0,
            render: id,
            ..Default::default()
        };
        // SAFETY: `target` is a live input record; the optional depth target list is null with count zero.
        let result = unsafe {
            disunity_offscreen_set_render_target(
                self.0,
                &raw const target,
                1,
                std::ptr::null(),
                0,
                -1,
                -1,
            )
        };
        assert_eq!(
            result.code, 0,
            "target binding failed with result {}",
            result.code
        );
        let clear = [0.0, 1.0, 0.0, 1.0];
        // SAFETY: `clear` is readable for the four color values required by the call.
        let result =
            unsafe { disunity_offscreen_clear_render_target(self.0, 1, clear.as_ptr(), 1.0, 0) };
        assert_eq!(
            result.code, 0,
            "target clear failed with result {}",
            result.code
        );
        id
    }

    /// Sets identity view and projection matrices.
    pub fn identity_view(&self, matrix: &[f32; 16]) {
        // SAFETY: The array holds the 16 readable values required for each matrix.
        let result = unsafe {
            disunity_offscreen_set_view_projection(self.0, matrix.as_ptr(), matrix.as_ptr())
        };
        assert_eq!(
            result.code, 0,
            "view setup failed with result {}",
            result.code
        );
    }

    /// Stores fixed mesh records after validating their counts against the descriptor.
    pub fn store_mesh(
        &self,
        identity: u64,
        info: &DisunityMeshInfo,
        vertices: &[DisunityMeshVertex],
        indices: &[u32],
        submeshes: &[DisunityMeshSubMesh],
    ) {
        assert_eq!(usize::try_from(info.vertex_count).unwrap(), vertices.len());
        assert_eq!(usize::try_from(info.index_count).unwrap(), indices.len());
        assert_eq!(
            usize::try_from(info.submesh_count).unwrap(),
            submeshes.len()
        );
        // SAFETY: All slices are live and their lengths equal the counts in `info`.
        let result = unsafe {
            disunity_mesh_store(
                self.0,
                identity,
                &raw const *info,
                vertices.as_ptr(),
                indices.as_ptr(),
                submeshes.as_ptr(),
            )
        };
        assert_eq!(
            result.code, 0,
            "mesh store failed with result {}",
            result.code
        );
    }

    /// Stores channel records after validating all descriptor counts against their slices.
    pub fn store_channels(
        &self,
        info: &DisunityMeshChannelsInfo,
        channels: &[DisunityMeshChannel],
        data: &[f32],
        indices: &[u32],
        ranges: &[DisunityMeshRange],
    ) {
        assert_eq!(usize::try_from(info.channel_count).unwrap(), channels.len());
        assert_eq!(usize::try_from(info.float_count).unwrap(), data.len());
        assert_eq!(usize::try_from(info.index_count).unwrap(), indices.len());
        assert_eq!(usize::try_from(info.range_count).unwrap(), ranges.len());
        // SAFETY: Each live slice length equals its corresponding descriptor count.
        let result = unsafe {
            disunity_mesh_channels_store(
                self.0,
                &raw const *info,
                channels.as_ptr(),
                data.as_ptr(),
                indices.as_ptr(),
                ranges.as_ptr(),
            )
        };
        assert_eq!(
            result.code, 0,
            "channel store failed with result {}",
            result.code
        );
    }

    /// Reads channels in two steps, sizing first and then allocating exact output capacities.
    pub fn read_channels(
        &self,
        identity: u64,
        generation: u64,
    ) -> (
        DisunityMeshChannelsInfo,
        Vec<DisunityMeshChannel>,
        Vec<f32>,
        Vec<u32>,
        Vec<DisunityMeshRange>,
    ) {
        let mut info = DisunityMeshChannelsInfo {
            identity,
            generation,
            ..Default::default()
        };
        // SAFETY: The info record is writable; null buffers request sizes only.
        let result = unsafe {
            disunity_mesh_channels_read(
                self.0,
                &raw mut info,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(
            result.code, 0,
            "channel sizing failed with result {}",
            result.code
        );
        info.generation = generation;
        let mut channels = vec![DisunityMeshChannel::default(); info.channel_count as usize];
        let mut data = vec![0.0; info.float_count as usize];
        let mut indices = vec![0; info.index_count as usize];
        let mut ranges = vec![DisunityMeshRange::default(); info.range_count as usize];
        // SAFETY: Every output slice has exactly the capacity reported by the sizing call.
        let result = unsafe {
            disunity_mesh_channels_read(
                self.0,
                &raw mut info,
                channels.as_mut_ptr(),
                data.as_mut_ptr(),
                indices.as_mut_ptr(),
                ranges.as_mut_ptr(),
            )
        };
        assert_eq!(
            result.code, 0,
            "channel read failed with result {}",
            result.code
        );
        (info, channels, data, indices, ranges)
    }

    /// Records an immediate mesh draw.
    pub fn draw_mesh(&self, mesh: u64, matrix: &[f32; 16], material: u64) {
        // SAFETY: `matrix` holds the 16 readable values required by the draw call.
        let result =
            unsafe { disunity_offscreen_draw_mesh(self.0, mesh, matrix.as_ptr(), material, 0, -1) };
        assert_eq!(
            result.code, 0,
            "mesh draw failed with result {}",
            result.code
        );
    }

    /// Requests pixels from a render target and returns the request id.
    pub fn request_pixels(&self, target: u64, width: u32, height: u32) -> u64 {
        let mut request = 0;
        // SAFETY: `request` is writable output storage for one request id.
        let result = unsafe {
            disunity_render_texture_read_pixels(
                self.0,
                target,
                0,
                0,
                width,
                height,
                &raw mut request,
            )
        };
        assert_eq!(
            result.code, 0,
            "pixel request failed with result {}",
            result.code
        );
        request
    }

    /// Creates and fills a compute buffer from its byte contents.
    pub fn compute_buffer(&self, bytes: &[u8]) -> (u64, u32) {
        assert!(bytes.len().is_multiple_of(4));
        let byte_count = u32::try_from(bytes.len()).expect("compute data length fits u32");
        let desc = DisunityComputeBufferDesc {
            count: u32::try_from(bytes.len() / 4).expect("compute word count fits u32"),
            stride: 4,
            kind: 0,
        };
        let mut buffer = 0;
        // SAFETY: `desc` is a live input record and `buffer` is writable output storage.
        let result =
            unsafe { disunity_compute_buffer_create(self.0, &raw const desc, &raw mut buffer) };
        assert_eq!(
            result.code, 0,
            "compute buffer creation failed with result {}",
            result.code
        );
        // SAFETY: `bytes` is readable for its derived byte count.
        let result =
            unsafe { disunity_compute_buffer_write(self.0, buffer, 0, bytes.as_ptr(), byte_count) };
        assert_eq!(
            result.code, 0,
            "compute buffer write failed with result {}",
            result.code
        );
        (buffer, byte_count)
    }

    /// Records a batch draw after checking every supplied slice against its record.
    pub fn draw_batch(
        &self,
        record: &DisunityDrawBatch,
        names: &[u8],
        words: &[u32],
        visible: &[u32],
        tags: &[u8],
    ) {
        assert_eq!(usize::try_from(record.names_len).unwrap(), names.len());
        assert_eq!(usize::try_from(record.metadata_count).unwrap(), words.len());
        assert_eq!(
            usize::try_from(record.visible_count).unwrap(),
            visible.len()
        );
        assert_eq!(usize::try_from(record.tags_len).unwrap(), tags.len());
        // SAFETY: The live record's declared lengths match all four input slices.
        let result = unsafe {
            disunity_offscreen_draw_mesh_batch(
                self.0,
                &raw const *record,
                names.as_ptr(),
                words.as_ptr(),
                visible.as_ptr(),
                tags.as_ptr(),
            )
        };
        assert_eq!(
            result.code, 0,
            "batch draw failed with result {}",
            result.code
        );
    }
}

impl Default for TestWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TestWorld {
    fn drop(&mut self) {
        // SAFETY: This guard created the world and drops it exactly once.
        let result = unsafe { disunity_world_destroy(self.0) };
        assert_eq!(
            result.code, 0,
            "world destruction failed with result {}",
            result.code
        );
    }
}
