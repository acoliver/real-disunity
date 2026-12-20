#[cfg(all(test, feature = "test-support"))]
use super::overlay_indexed;
#[cfg(all(feature = "test-support", target_os = "linux"))]
use super::{Draw, PassWitness};
use super::{
    DynamicGpu, QuadDraw, RenderPass, pass_state::OverlayPassState, scissor_rect,
    stream_images::StreamPlaneSet,
};
use crate::upload::MATERIAL_GROUP;
use std::{ops::Range, sync::Arc};
use worldrunner_world_simulation::ui::presentation::{UiBlur, UiDrawKind};

#[derive(Clone, Copy)]
pub(crate) struct OverlayPipelines<'a> {
    pub ordinary: &'a wgpu::RenderPipeline,
    pub depth: Option<&'a wgpu::RenderPipeline>,
    pub depth_group: Option<&'a wgpu::BindGroup>,
    pub stream: Option<&'a wgpu::RenderPipeline>,
    pub blur: Option<(&'a wgpu::RenderPipeline, &'a wgpu::BindGroup)>,
}

impl DynamicGpu {
    pub(crate) fn overlay_filters(&self) -> impl Iterator<Item = UiBlur> + '_ {
        self.draws.iter().filter_map(|draw| match draw.back_buffer {
            Some(UiDrawKind::BackBuffer(filter)) => Some(filter),
            _ => None,
        })
    }

    /// A pass ends at the next blur that needs a new capture. Ordinary draws can follow a
    /// blur in the same pass, and a fully clipped draw cannot invalidate its capture.
    pub(crate) fn overlay_passes(
        &self,
        viewport: [u32; 2],
    ) -> impl Iterator<Item = (Range<usize>, Option<UiBlur>)> + '_ {
        let mut start = 0;
        std::iter::from_fn(move || {
            let mut end = start;
            let mut filter = None;
            let mut has_draws = false;
            while let Some(draw) = self.draws.get(end) {
                if let Some(UiDrawKind::BackBuffer(next)) = draw.back_buffer {
                    if has_draws || filter.is_some_and(|current| current != next) {
                        break;
                    }
                    filter = Some(next);
                }
                has_draws = has_draws || super::scissor_rect(draw.clip_rect, viewport).is_some();
                end += 1;
            }
            let range = start..end;
            start = end;
            (!range.is_empty()).then_some((range, filter))
        })
    }

    /// Records visible draws in painter order, including depth-tested annotations and streams.
    /// Returns the total and depth-tested draw and instance counts.
    pub(crate) fn draw_overlay(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: OverlayPipelines<'_>,
        viewport: [u32; 2],
        range: Range<usize>,
        #[cfg(all(feature = "test-support", target_os = "linux"))] witness: Option<
            &PassWitness<'_>,
        >,
    ) -> (crate::draw::DrawCount, crate::draw::DrawCount) {
        let mut count = crate::draw::DrawCount::default();
        let mut tested = crate::draw::DrawCount::default();
        if range.is_empty() {
            return (count, tested);
        }
        let index_buffer = self.indices.as_ref().expect("resident quads have indices");
        pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        let mut state = OverlayPassState::default();
        let context = OverlayContext {
            pipelines,
            viewport,
            stream_slots: &self.stream_slots,
        };
        for draw in &self.draws[range] {
            let Some(depth_tested) = record_overlay_item(
                pass,
                &mut state,
                draw,
                context,
                #[cfg(all(feature = "test-support", target_os = "linux"))]
                witness,
            ) else {
                continue;
            };
            count.draw(u64::from(draw.instance_count));
            if depth_tested {
                tested.draw(u64::from(draw.instance_count));
            }
        }
        (count, tested)
    }
}

#[derive(Clone, Copy)]
struct OverlayContext<'a> {
    pipelines: OverlayPipelines<'a>,
    viewport: [u32; 2],
    stream_slots: &'a [Arc<StreamPlaneSet>],
}

fn select_pipeline<'a>(
    draw: &QuadDraw,
    pipelines: OverlayPipelines<'a>,
) -> &'a wgpu::RenderPipeline {
    if let Some((pipeline, _)) = draw.back_buffer.and(pipelines.blur) {
        pipeline
    } else if draw.stream_slot.is_some() {
        pipelines.stream.expect("prepared stream pipeline")
    } else if draw.depth_test {
        pipelines
            .depth
            .expect("prepared depth-tested overlay pipeline")
    } else {
        pipelines.ordinary
    }
}

fn bind_groups(
    pass: &mut RenderPass<'_>,
    state: &mut OverlayPassState,
    draw: &QuadDraw,
    context: OverlayContext<'_>,
) {
    if let Some(slot) = draw.stream_slot {
        state.set_bind_group(pass, 3, &context.stream_slots[slot].group);
    } else {
        if let Some((_, group)) = draw.back_buffer.and(context.pipelines.blur) {
            state.set_bind_group(pass, 3, group);
        }
        let material = draw
            .material
            .as_ref()
            .expect("ordinary overlay material group");
        state.set_bind_group(pass, MATERIAL_GROUP, material);
    }
    let distance = draw.distance.as_ref().expect("overlay distance group");
    state.set_bind_group(pass, 2, &distance.group);
}

fn record_overlay_item(
    pass: &mut RenderPass<'_>,
    state: &mut OverlayPassState,
    draw: &QuadDraw,
    context: OverlayContext<'_>,
    #[cfg(all(feature = "test-support", target_os = "linux"))] witness: Option<&PassWitness<'_>>,
) -> Option<bool> {
    let effective_scissor = scissor_rect(draw.clip_rect, context.viewport)?;
    state.set_scissor(pass, effective_scissor);
    if draw.back_buffer.is_some() {
        assert!(context.pipelines.blur.is_some(), "prepared blur capture");
    }
    let selected_pipeline = select_pipeline(draw, context.pipelines);
    let pipeline_changed = state.set_pipeline(pass, selected_pipeline);
    if draw.depth_test && (pipeline_changed || state.bind_group_held(0).is_none()) {
        state.set_bind_group(
            pass,
            0,
            context
                .pipelines
                .depth_group
                .expect("depth-tested overlay bind group"),
        );
    }
    bind_groups(pass, state, draw, context);
    let resources = &draw.resources;
    let corners = resources
        .corner_colors
        .as_ref()
        .expect("overlay quads carry corner colours");
    state.set_vertex_buffer(pass, 0, &resources.vertices);
    state.set_vertex_buffer(pass, 1, &resources.instance);
    state.set_vertex_buffer(pass, 2, &resources.tint);
    state.set_vertex_buffer(pass, 3, corners);
    let (first_index, end_index) = (0, resources.index_count);
    let base_vertex = 0;
    let (first_instance, end_instance) = (0, draw.instance_count);
    pass.draw_indexed(
        first_index..end_index,
        base_vertex,
        first_instance..end_instance,
    );
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    if draw.stream_slot.is_none() {
        record_witness(
            draw,
            selected_pipeline,
            context.viewport,
            effective_scissor,
            witness,
        );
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
