use std::ops::Range;
use std::sync::Arc;

use super::{CheckedBindings, ContractError, RasterPass, ResourceRegistry};
#[cfg(feature = "test-support")]
mod atlas_attestation;

/// Immutable draw packet. Providers return packets, never encoder callbacks.
#[derive(Clone, Debug)]
pub struct CheckedDraw {
    data: Arc<DrawData>,
    stencil_reference: Option<u32>,
    scissor: Option<[u32; 4]>,
    viewport: Option<[f32; 4]>,
}

#[derive(Clone, Debug)]
struct DrawData {
    pipeline: wgpu::RenderPipeline,
    bindings: Vec<CheckedBindings>,
    targets: Vec<Option<wgpu::ColorTargetState>>,
    depth: Option<wgpu::DepthStencilState>,
    samples: u32,
    geometry: super::DrawGeometry,
    vertex_abi: Vec<super::geometry::VertexAbi>,
    primitive: wgpu::PrimitiveState,
    #[cfg(feature = "test-support")]
    sample_mask: u64,
    #[cfg(feature = "test-support")]
    alpha_to_coverage_enabled: bool,
}

impl CheckedDraw {
    /// Retains the actual creation contract, rather than accepting caller-reported metadata.
    /// The descriptor layout is replaced with a layout built from the checked groups.
    pub fn new(
        device: &wgpu::Device,
        descriptor: &wgpu::RenderPipelineDescriptor<'_>,
        bindings: Vec<CheckedBindings>,
        vertices: Range<u32>,
        instances: Range<u32>,
    ) -> Result<Self, ContractError> {
        Self::with_geometry(
            device,
            descriptor,
            bindings,
            super::DrawGeometry {
                vertex_buffers: Vec::new(),
                index: None,
                elements: vertices,
                base_vertex: 0,
                instances,
                indirect: None,
            },
        )
    }
    /// Registers the pipeline vertex ABI and all actual geometry bindings.
    pub fn with_geometry(
        device: &wgpu::Device,
        descriptor: &wgpu::RenderPipelineDescriptor<'_>,
        bindings: Vec<CheckedBindings>,
        geometry: super::DrawGeometry,
    ) -> Result<Self, ContractError> {
        if descriptor.multiview_mask.is_some()
            || bindings.len() > device.limits().max_bind_groups as usize
        {
            return Err(ContractError::Pipeline);
        }
        if strip_format_mismatch(&descriptor.primitive, &geometry) {
            return Err(ContractError::Pipeline);
        }
        let vertex_abi = geometry.register(device, descriptor.vertex.buffers)?;
        super::layout_limits::validate(device, bindings.iter())?;
        let layouts: Vec<_> = bindings.iter().map(|group| Some(group.layout())).collect();
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            bind_group_layouts: &layouts,
            ..Default::default()
        });
        let descriptor = wgpu::RenderPipelineDescriptor {
            layout: Some(&layout),
            ..descriptor.clone()
        };
        let data = DrawData {
            pipeline: device.create_render_pipeline(&descriptor),
            bindings,
            targets: descriptor
                .fragment
                .as_ref()
                .map_or_else(Vec::new, |fragment| fragment.targets.to_vec()),
            depth: descriptor.depth_stencil.clone(),
            samples: descriptor.multisample.count,
            geometry,
            vertex_abi,
            primitive: descriptor.primitive,
            #[cfg(feature = "test-support")]
            sample_mask: descriptor.multisample.mask,
            #[cfg(feature = "test-support")]
            alpha_to_coverage_enabled: descriptor.multisample.alpha_to_coverage_enabled,
        };
        Ok(Self {
            data: Arc::new(data),
            stencil_reference: None,
            scissor: None,
            viewport: None,
        })
    }

    pub(super) fn bindings(&self) -> &[CheckedBindings] {
        &self.data.bindings
    }

    /// Actual color target write masks retained from the checked pipeline descriptor.
    pub fn color_write_masks(&self) -> impl Iterator<Item = Option<wgpu::ColorWrites>> + '_ {
        self.data
            .targets
            .iter()
            .map(|target| target.as_ref().map(|target| target.write_mask))
    }

    /// Actual write masks and blend states retained from this draw's pipeline.
    pub fn color_target_states(
        &self,
    ) -> impl Iterator<Item = Option<(wgpu::ColorWrites, Option<wgpu::BlendState>)>> + '_ {
        self.data.targets.iter().map(|target| {
            target
                .as_ref()
                .map(|target| (target.write_mask, target.blend))
        })
    }

    /// The checked geometry's index presence and exact element and instance ranges.
    pub fn geometry_ranges(&self) -> (bool, Range<u32>, Range<u32>) {
        (
            self.data.geometry.index.is_some(),
            self.data.geometry.elements.clone(),
            self.data.geometry.instances.clone(),
        )
    }

    /// Whether this checked draw has indexed elements, instances and a nonempty write mask at `slot`.
    /// An indirect draw counts: its instance count is unknown, so it may write.
    pub fn has_indexed_color_write(&self, slot: usize) -> bool {
        self.data.geometry.index.is_some()
            && self.data.geometry.elements.start < self.data.geometry.elements.end
            && self.data.geometry.instances.start < self.data.geometry.instances.end
            && self
                .data
                .targets
                .get(slot)
                .and_then(Option::as_ref)
                .is_some_and(|target| !target.write_mask.is_empty())
    }

    /// Attests the fixed atlas draw contract from this packet's original descriptor and geometry.
    /// `Some` carries the recorded ranges; stencil reference, scissor, and viewport remain inherited
    /// from the pass. Shader behavior, pass attachments, and inherited runtime values are outside
    /// this attestation.
    #[cfg(feature = "test-support")]
    pub fn checked_atlas_attestation(&self) -> Option<(Range<u32>, Range<u32>)> {
        let facts = atlas_attestation::DescriptorFacts {
            targets: &self.data.targets,
            has_depth_stencil: self.data.depth.is_some(),
            primitive: self.data.primitive,
            multisample: wgpu::MultisampleState {
                count: self.data.samples,
                mask: self.data.sample_mask,
                alpha_to_coverage_enabled: self.data.alpha_to_coverage_enabled,
            },
            vertex_layout_count: self.data.vertex_abi.len(),
            binding_count: self.data.bindings.len(),
            vertex_buffer_count: self.data.geometry.vertex_buffers.len(),
            has_index_buffer: self.data.geometry.index.is_some(),
            base_vertex: self.data.geometry.base_vertex,
            vertex_range: self.data.geometry.elements.clone(),
            instance_range: self.data.geometry.instances.clone(),
            has_pass_overrides: self.stencil_reference.is_some()
                || self.scissor.is_some()
                || self.viewport.is_some(),
        };
        (self.data.geometry.indirect.is_none() && facts.matches()).then(|| {
            (
                self.data.geometry.elements.clone(),
                self.data.geometry.instances.clone(),
            )
        })
    }
    /// Clones the actual pipeline created and retained by this checked draw.
    #[cfg(feature = "test-support")]
    pub fn pipeline_identity(&self) -> wgpu::RenderPipeline {
        self.data.pipeline.clone()
    }
    /// The stencil reference the draw sets on the pass before it draws. The pipeline's stencil
    /// test and `Replace` operations read it; a draw that sets none leaves the pass's reference,
    /// which is 0 until one is set. The reference is the draw's and not the pipeline's, so draws
    /// of one pipeline may each carry another.
    #[must_use]
    pub fn with_stencil_reference(self, reference: u32) -> Self {
        Self {
            stencil_reference: Some(reference),
            ..self
        }
    }
    /// The rectangle the draw clips to, which it sets on the pass before it draws: x, y, width and
    /// height in texels of the pass's attachments from the top left, as a pass's scissor is. The
    /// rectangle must lie inside the attachments. A draw that sets none draws with the scissor the
    /// pass holds, which covers the attachments until one is set.
    #[must_use]
    pub fn with_scissor(self, rect: [u32; 4]) -> Self {
        Self {
            scissor: Some(rect),
            ..self
        }
    }
    /// The rectangle the draw maps clip space to, which it sets on the pass before it draws: x, y,
    /// width and height in texels of the pass's attachments from the top left, with depth over
    /// 0 to 1. The rectangle must lie inside the attachments and have an area. A draw that sets
    /// none draws with the viewport the pass holds, which is the whole attachments until one is set.
    #[must_use]
    pub fn with_viewport(self, rect: [f32; 4]) -> Self {
        Self {
            viewport: Some(rect),
            ..self
        }
    }
    /// Another draw of this pipeline with other bindings and geometry.
    ///
    /// The pipeline is not created again. The bind groups must have the layouts this draw's
    /// groups have, in the same order, and the geometry the same number of vertex streams. Their
    /// ranges and index format are checked as for a new draw.
    pub fn rebind(
        &self,
        bindings: Vec<CheckedBindings>,
        geometry: super::DrawGeometry,
    ) -> Result<Self, ContractError> {
        if bindings.len() != self.data.bindings.len()
            || bindings
                .iter()
                .zip(&self.data.bindings)
                .any(|(new, old)| new.layout_entries() != old.layout_entries())
            || strip_format_mismatch(&self.data.primitive, &geometry)
        {
            return Err(ContractError::Pipeline);
        }
        geometry.check_shape(self.data.vertex_abi.len())?;
        geometry.check_ranges(&self.data.vertex_abi)?;
        Ok(Self {
            data: Arc::new(DrawData {
                bindings,
                geometry,
                ..(*self.data).clone()
            }),
            ..self.clone()
        })
    }
    /// Whether the geometry and every bound resource are still the registry's current backing.
    pub(super) fn check_fresh(&self, registry: &ResourceRegistry) -> Result<(), ContractError> {
        self.data.geometry.check_fresh(registry)?;
        for binding in &self.data.bindings {
            binding.check_fresh_views(registry)?;
            binding.check_fresh_buffers(registry)?;
        }
        Ok(())
    }

    /// Whether `other` names the same packet data, so a freshness check of one stands for the
    /// other. This is the identity the reused-operation walk keeps: the same packet data is
    /// checked once, and every later draw of it is checked only when its packet data differs.
    /// The comparison is by the draw's own data, so a rebind or a new packet of the same
    /// pipeline with different bindings or geometry checks again.
    pub(super) fn same_freshness(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }

    pub(super) fn validate(
        &self,
        registry: &ResourceRegistry,
        pass: &RasterPass,
        buffers: &[super::BufferUse],
    ) -> Result<(), ContractError> {
        self.data.geometry.validate(registry, buffers)?;
        self.data.geometry.check_ranges(&self.data.vertex_abi)?;
        if self.data.targets.len() != pass.colors.len() {
            return Err(ContractError::Pipeline);
        }
        for (target, attachment) in self.data.targets.iter().zip(&pass.colors) {
            match (target, attachment) {
                (Some(target), Some(attachment)) => {
                    let allocation = registry.allocation(attachment.view.allocation())?;
                    if target.format != attachment.view.format()
                        || self.data.samples != allocation.texture.sample_count()
                    {
                        return Err(ContractError::Pipeline);
                    }
                }
                (None, None) => {}
                _ => return Err(ContractError::Pipeline),
            }
        }
        match (&self.data.depth, &pass.depth) {
            (Some(state), Some(attachment)) => {
                let texture = &registry.allocation(attachment.view.allocation())?.texture;
                if state.format != attachment.view.format()
                    || self.data.samples != texture.sample_count()
                    || (attachment.read_only && state.depth_write_enabled == Some(true))
                {
                    return Err(ContractError::Pipeline);
                }
            }
            (None, None) => {}
            _ => return Err(ContractError::Pipeline),
        }
        for binding in &self.data.bindings {
            binding.validate(registry, pass)?;
        }
        Ok(())
    }
    pub(super) fn encode_witnessed(&self, pass: &mut super::raster::DrawsLivePass<'_, '_, '_>) {
        let mut pass = pass.reborrow();
        pass.encode_draw(self);
        #[cfg(feature = "test-support")]
        super::operations::record_draw(self, Some(pass.provenance()));
    }

    /// Whether the pipeline reads or writes the stencil reference.
    pub(super) fn needs_stencil_reference(&self) -> bool {
        self.data
            .depth
            .as_ref()
            .is_some_and(|depth| depth.stencil.is_enabled() && depth.stencil.needs_ref_value())
    }

    pub(super) fn samples(&self) -> u32 {
        self.data.samples
    }

    /// The stencil reference, viewport and scissor this draw sets before it draws.
    pub(super) fn pass_state(&self) -> (Option<u32>, Option<[f32; 4]>, Option<[u32; 4]>) {
        (self.stencil_reference, self.viewport, self.scissor)
    }

    /// Whether `other` is the same packet: the same pipeline, groups and geometry, and the same
    /// pass state.
    pub(super) fn same_data(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }

    pub(super) fn same_packet(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data) && self.pass_state() == other.pass_state()
    }

    /// Records what `encode_commands` records except the pass state, which a bundle cannot set.
    pub(super) fn encode_bundle<'a>(&'a self, bundle: &mut wgpu::RenderBundleEncoder<'a>) {
        bundle.set_pipeline(&self.data.pipeline);
        for (index, binding) in self.data.bindings.iter().enumerate() {
            bundle.set_bind_group(
                u32::try_from(index).expect("bounded binding count"),
                binding.group(),
                binding.dynamic_offsets(),
            );
        }
        self.data.geometry.encode_bundle(bundle);
    }

    /// Reports the draw to the test-support trace without recording it, as `encode_witnessed`
    /// does for a draw recorded one by one.
    #[cfg(feature = "test-support")]
    pub(super) fn observe_witnessed(&self, pass: &mut super::raster::DrawsLivePass<'_, '_, '_>) {
        super::operations::record_draw(self, Some(pass.reborrow().provenance()));
    }

    pub(super) fn encode_commands(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        state: &mut super::pass_state::PassState,
    ) {
        super::encode_stats::add(super::encode_stats::Count::DrawsRecorded, 1);
        state.set_pipeline(pass, &self.data.pipeline);
        if let Some(reference) = self.stencil_reference {
            state.set_stencil_reference(pass, reference);
        }
        if let Some(rect) = self.viewport {
            state.set_viewport(pass, rect);
        }
        if let Some(rect) = self.scissor {
            state.set_scissor(pass, rect);
        }
        for (index, binding) in self.data.bindings.iter().enumerate() {
            state.set_bind_group(
                pass,
                u32::try_from(index).expect("bounded binding count"),
                binding.group(),
                binding.dynamic_offsets(),
            );
        }
        self.data.geometry.encode(pass, state);
    }

    #[cfg(feature = "test-support")]
    pub(super) fn native_command(
        &self,
        live_pass: Option<super::operations::LiveDrawPass>,
    ) -> super::operations::NativeDrawCommand {
        super::operations::NativeDrawCommand {
            draw_identity: std::ptr::from_ref(self).addr(),
            checked_draw: self.clone(),
            pipeline: self.pipeline_identity(),
            geometry: self.data.geometry.clone(),
            bindings: self.data.bindings.clone(),
            atlas_ranges: self.checked_atlas_attestation(),
            live_pass,
        }
    }
}

/// A strip topology restarts on the pipeline's index format, so an index buffer of another format
/// is not one this pipeline can draw.
fn strip_format_mismatch(primitive: &wgpu::PrimitiveState, geometry: &super::DrawGeometry) -> bool {
    matches!(
        primitive.topology,
        wgpu::PrimitiveTopology::LineStrip | wgpu::PrimitiveTopology::TriangleStrip
    ) && geometry
        .index
        .as_ref()
        .is_some_and(|index| primitive.strip_index_format != Some(index.format))
}
