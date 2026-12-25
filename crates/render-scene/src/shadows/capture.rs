use super::{ShadowError, ShadowedScene, resources};
use crate::shader::ForwardSources;

pub(crate) fn capture_sources(shadowed: bool) -> ForwardSources<'static> {
    if shadowed {
        ForwardSources {
            object: resources::SHADOWED_WGSL,
            terrain: resources::shadowed_terrain_source(),
        }
    } else {
        ForwardSources::STOCK
    }
}
impl ShadowedScene {
    /// Replays against a host's selected frame products: the directional map, the opaque
    /// receiver state and the host's AO and environment bindings.
    pub fn encode_term_capture(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        capture: &crate::compositor::terms::TermCapture,
        scheduler: &crate::compositor::ConfiguredFrameRenderer,
    ) -> Result<(), ShadowError> {
        self.map.retain(encoder)?;
        scheduler.encode_term_capture(
            device,
            encoder,
            capture,
            &self.gpu,
            Some(crate::compositor::terms::ShadowBinding {
                layout: &self.shadow_layout,
                group: &self.map.group,
            }),
        )?;
        Ok(())
    }

    pub(super) fn encode_term_captures(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        captures: &[crate::compositor::terms::TermCapture],
        scheduler: &crate::compositor::FrameRenderer,
    ) -> Result<(), ShadowError> {
        for capture in captures {
            self.map.retain(encoder)?;
            capture.encode_with_frame(
                device,
                encoder,
                &self.gpu,
                crate::compositor::terms::FrameBindings {
                    shadow: Some(crate::compositor::terms::ShadowBinding {
                        layout: &self.shadow_layout,
                        group: &self.map.group,
                    }),
                    frame: Some(scheduler),
                },
            )?;
        }
        Ok(())
    }
}
