#[cfg(all(test, feature = "test-support"))]
use super::overlay_indexed;
#[cfg(all(feature = "test-support", target_os = "linux"))]
use super::{Buffer, Draw, PassWitness};
use super::{
    BufferUsages, Device, DynamicQuad, MATERIAL_GROUP, MATERIAL_UNIFORM_BYTES, QuadBindings,
    QuadDraw, QuadResources, Queue, RenderPass, set_scissor, upload_buffer,
};

pub(super) struct QuadUploadData<'a> {
    pub(super) vertices: &'a [u8],
    pub(super) instances: &'a [u8],
    pub(super) tints: &'a [u8],
    pub(super) corner_colors: Option<&'a [u8]>,
}

pub(super) fn upload_resources(
    device: &Device,
    queue: &Queue,
    bindings: &QuadBindings<'_>,
    quad: &DynamicQuad,
    upload: &QuadUploadData<'_>,
) -> QuadResources {
    let albedo = quad.texture.map_or(bindings.placeholder.texture, |index| {
        &bindings.textures.textures[index]
    });
    let albedo_view = quad.texture.map_or(bindings.placeholder.view, |index| {
        &bindings.textures.views[index]
    });
    let sampler = quad
        .texture
        .map_or(bindings.sampler, |index| &bindings.samplers[index]);
    QuadResources {
        vertices: upload_buffer(
            device,
            queue,
            "dynamic quad",
            BufferUsages::VERTEX,
            upload.vertices,
        ),
        instance: upload_buffer(
            device,
            queue,
            "dynamic instances",
            BufferUsages::VERTEX,
            upload.instances,
        ),
        tint: upload_buffer(
            device,
            queue,
            "dynamic tints",
            BufferUsages::VERTEX,
            upload.tints,
        ),
        corner_colors: bindings.overlay_layout.map(|_| {
            upload_buffer(
                device,
                queue,
                "overlay corner colours",
                BufferUsages::VERTEX,
                upload.corner_colors.expect("overlay corner bytes"),
            )
        }),
        material: upload_buffer(
            device,
            queue,
            "dynamic material",
            BufferUsages::UNIFORM,
            &[0u8; MATERIAL_UNIFORM_BYTES],
        ),
        albedo: albedo.clone(),
        albedo_view: albedo_view.clone(),
        sampler: sampler.clone(),
        indices: bindings.indices.clone(),
        index_count: if quad.triangle_uv.is_some() { 3 } else { 6 },
    }
}

pub(super) fn record_overlay_item(
    pass: &mut RenderPass<'_>,
    draw: &QuadDraw,
    pipeline: &wgpu::RenderPipeline,
    viewport: [u32; 2],
    depth_pipeline: Option<&wgpu::RenderPipeline>,
    #[cfg(all(feature = "test-support", target_os = "linux"))] index_buffer: &Buffer,
    #[cfg(all(feature = "test-support", target_os = "linux"))] witness: Option<&PassWitness<'_>>,
) -> Option<bool> {
    // The applied scissor is recorded by the Linux witness or the cross-platform test recorder.
    #[cfg(all(feature = "test-support", any(test, target_os = "linux")))]
    let effective_scissor = set_scissor(pass, draw.clip_rect, viewport)?;
    #[cfg(not(all(feature = "test-support", any(test, target_os = "linux"))))]
    set_scissor(pass, draw.clip_rect, viewport)?;
    let selected_pipeline = if draw.depth_test {
        depth_pipeline.expect("prepared depth-tested overlay pipeline")
    } else {
        pipeline
    };
    pass.set_pipeline(selected_pipeline);
    let material = draw
        .material
        .as_ref()
        .expect("overlay quads carry a material group");
    pass.set_bind_group(MATERIAL_GROUP, material, &[]);
    let distance = draw.distance.as_ref().expect("overlay distance group");
    pass.set_bind_group(2, distance, &[]);
    let resources = &draw.resources;
    let corners = resources
        .corner_colors
        .as_ref()
        .expect("overlay quads carry corner colours");
    pass.set_vertex_buffer(0, resources.vertices.slice(..));
    pass.set_vertex_buffer(1, resources.instance.slice(..));
    pass.set_vertex_buffer(2, resources.tint.slice(..));
    pass.set_vertex_buffer(3, corners.slice(..));
    let (first_index, end_index) = (0, resources.index_count);
    let base_vertex = 0;
    let (first_instance, end_instance) = (0, draw.instance_count);
    pass.draw_indexed(
        first_index..end_index,
        base_vertex,
        first_instance..end_instance,
    );
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    if let Some(chronology_token) = witness.and_then(PassWitness::draw_token) {
        PassWitness::draw(Draw {
            pipeline: selected_pipeline.clone(),
            depth_tested: draw.depth_test,
            viewport_extent: viewport,
            authored_clip: draw.clip_rect,
            scissor: effective_scissor,
            index_buffer: index_buffer.clone(),
            index_format: wgpu::IndexFormat::Uint32,
            indices: first_index..end_index,
            base_vertex,
            instances: first_instance..end_instance,
            material_group: material.clone(),
            distance_group: distance.clone(),
            texture: resources.albedo.clone(),
            texture_view: resources.albedo_view.clone(),
            sampler: resources.sampler.clone(),
            streams: [
                resources.vertices.clone(),
                resources.instance.clone(),
                resources.tint.clone(),
                corners.clone(),
            ],
            vertex_uv_bytes: draw.vertex_uv_bytes.clone(),
            distance_uniform_bytes: draw.distance_uniform_bytes.clone(),
            sampler_creation: draw.sampler_creation,
            geometry_creation: draw
                .geometry_creation
                .clone()
                .expect("overlay draws carry geometry creation evidence"),
            chronology_token,
        });
    }
    #[cfg(all(test, feature = "test-support"))]
    overlay_indexed::record(overlay_indexed::IndexedCommand {
        depth_tested: draw.depth_test,
        scissor: effective_scissor,
        index_count: resources.index_count,
        instances: draw.instance_count,
    });
    Some(draw.depth_test)
}
