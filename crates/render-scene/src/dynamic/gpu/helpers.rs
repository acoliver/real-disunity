#[cfg(all(test, feature = "test-support"))]
use super::overlay_indexed;
#[cfg(all(feature = "test-support", target_os = "linux"))]
use super::{Draw, PassWitness};
use super::{QuadDraw, RenderPass, set_scissor};
use crate::upload::MATERIAL_GROUP;

pub(super) fn record_overlay_item(
    pass: &mut RenderPass<'_>,
    draw: &QuadDraw,
    pipeline: &wgpu::RenderPipeline,
    viewport: [u32; 2],
    depth_pipeline: Option<&wgpu::RenderPipeline>,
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
    pass.set_bind_group(2, &distance.group, &[]);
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
    record_witness(
        draw,
        selected_pipeline,
        viewport,
        effective_scissor,
        witness,
    );
    #[cfg(all(test, feature = "test-support"))]
    overlay_indexed::record(overlay_indexed::IndexedCommand {
        depth_tested: draw.depth_test,
        scissor: effective_scissor,
        index_count: resources.index_count,
        instances: draw.instance_count,
    });
    Some(draw.depth_test)
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
fn record_witness(
    draw: &QuadDraw,
    selected_pipeline: &wgpu::RenderPipeline,
    viewport: [u32; 2],
    effective_scissor: [u32; 4],
    witness: Option<&PassWitness<'_>>,
) {
    let resources = &draw.resources;
    if let Some(chronology_token) = witness.and_then(PassWitness::draw_token) {
        let distance = draw.distance.as_ref().expect("overlay distance group");
        PassWitness::draw(Draw {
            pipeline: selected_pipeline.clone(),
            depth_tested: draw.depth_test,
            viewport_extent: viewport,
            authored_clip: draw.clip_rect,
            scissor: effective_scissor,
            index_buffer: resources.indices.clone(),
            index_format: wgpu::IndexFormat::Uint32,
            indices: 0..resources.index_count,
            base_vertex: 0,
            instances: 0..draw.instance_count,
            material_group: draw
                .material
                .as_ref()
                .expect("overlay material group")
                .clone(),
            distance_group: distance.group.clone(),
            texture: resources.albedo.clone(),
            texture_view: resources.albedo_view.clone(),
            sampler: resources.sampler.clone(),
            streams: [
                resources.vertices.clone(),
                resources.instance.clone(),
                resources.tint.clone(),
                resources
                    .corner_colors
                    .as_ref()
                    .expect("overlay corner colours")
                    .clone(),
            ],
            vertex_uv_bytes: draw.vertex_uv_bytes.clone(),
            distance_uniform_bytes: distance.bytes.clone(),
            sampler_creation: draw.sampler_creation,
            geometry_creation: draw
                .geometry_creation
                .clone()
                .expect("overlay draws carry geometry creation evidence"),
            chronology_token,
        });
    }
}
