//! Contour entry points in the same object program context as the opaque producer.
use super::{
    BindGroupLayout, Context, DescriptionText, Device, Entry, PipelineKey, RenderState,
    ResourceKind, ResourceLayout, ShaderStages, TextureFormat, declare,
};
use worldrunner_render_program::binding::BindingAddress;

pub(super) const SEMANTIC: &str = "object.contour_id";
pub(super) const BINDING: u32 = 30;

/// A cached contour ID group and the tracked uniform buffer it binds.
pub(super) struct ContourGroup {
    pub(super) group: wgpu::BindGroup,
    pub(super) _buffer: worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
}

pub(super) fn layout(device: &Device) -> BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("contour ID only"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: BINDING,
            visibility: ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(16),
            },
            count: None,
        }],
    })
}

pub(super) fn bindings() -> ResourceLayout {
    ResourceLayout::new(vec![declare(
        BindingAddress {
            set: 2,
            binding: BINDING,
        },
        SEMANTIC,
        ShaderStages::FRAGMENT,
        ResourceKind::Uniform { min_size: 16 },
    )])
}

impl Context {
    /// The same vertex source, constants, winding and skin layout as the producer. The
    /// contour entry has no lighting dependency and lends only its ID at set two.
    pub(crate) fn contour(&self) -> Self {
        self.0
            .contour
            .write()
            .get_or_insert_with(|| {
                use crate::object::contexts::{ObjectContextInputs, StoredText, TextOrigin};
                let mut description = self.0.description.clone();
                description.text = match &description.text {
                    DescriptionText::Object(stored) => match stored.origin() {
                        TextOrigin::Inputs(ObjectContextInputs::Forward(forward)) => {
                            DescriptionText::Object(StoredText::built(
                                ObjectContextInputs::Contour(*forward),
                            ))
                        }
                        TextOrigin::Inputs(other) => {
                            panic!("contour of a non-forward context: {other:?}")
                        }
                        #[cfg(test)]
                        TextOrigin::Verbatim(_) => {
                            let source = crate::object::contexts::built_or_panic(
                                crate::object::contexts::step::contour(description.source()),
                            );
                            DescriptionText::Object(StoredText::verbatim(&source, false))
                        }
                    },
                    DescriptionText::Celestial(_) => panic!("contour of a celestial context"),
                };
                description.colors = vec![TextureFormat::R8Uint];
                description.shadow = None;
                description.screen = None;
                description.entry = Entry::Contour;
                Self::new(description, &self.0.family)
            })
            .clone()
    }

    pub(crate) fn contour_group(
        &self,
        id: u8,
        census: &worldrunner_render_gpu::census::MemoryCensus,
    ) -> Result<wgpu::BindGroup, worldrunner_render_post::FrameError> {
        let mut groups = self.0.contour_groups.write();
        if let Some(cached) = groups.get(&id) {
            return Ok(cached.group.clone());
        }
        let buffer = census.create_buffer_init(
            self.device(),
            "immutable contour ID",
            worldrunner_render_gpu::census::ResourceClass::Uniform,
            &wgpu::util::BufferInitDescriptor {
                label: Some("immutable contour ID"),
                contents: &[u32::from(id).to_le_bytes(), [0; 4], [0; 4], [0; 4]].concat(),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        )?;
        let group = self.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("contour ID only"),
            layout: self.contour_layout(),
            entries: &[wgpu::BindGroupEntry {
                binding: BINDING,
                resource: buffer.as_entire_binding(),
            }],
        });
        groups.insert(
            id,
            ContourGroup {
                group: group.clone(),
                _buffer: buffer,
            },
        );
        Ok(group)
    }

    pub(crate) fn contour_layout(&self) -> &BindGroupLayout {
        self.0
            .contour_layout
            .as_ref()
            .expect("contour context owns its ID layout")
    }
}

pub(super) fn entry(key: PipelineKey) -> &'static str {
    match (key.relief, key.masked) {
        (false, false) => "fs_contour_opaque",
        (false, true) => "fs_contour_masked",
        (true, false) => "fs_contour_relief_opaque",
        (true, true) => "fs_contour_relief_masked",
    }
}

pub(super) fn state(mut state: RenderState) -> RenderState {
    let depth = state.depth.as_mut().expect("object depth state");
    depth.test = wgpu::CompareFunction::Equal;
    depth.write = false;
    state.stencil = None;
    state.raster.alpha_to_coverage = false;
    state
}

#[cfg(test)]
#[path = "contour_tests.rs"]
mod tests;
