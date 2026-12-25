use worldrunner_render_plan::{AttributeFormat, DeclaredVertexFormat};
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::{VertexBufferSpec, VertexLayoutSpec};

use crate::geometry::{DRAW_INSTANCE_STRIDE, draw_instance_attributes};

pub(super) fn declared_layout(
    format: &DeclaredVertexFormat,
) -> Result<VertexLayoutSpec, ProgramError> {
    let instance = draw_instance_attributes();
    if format.attributes.iter().any(|attribute| {
        instance
            .iter()
            .any(|instance_attribute| attribute.location == instance_attribute.shader_location)
    }) {
        return Err(ProgramError::UnsupportedState {
            what: "declared vertex format collides with engine instance attribute locations",
        });
    }
    let attributes = format
        .attributes
        .iter()
        .map(|attribute| wgpu::VertexAttribute {
            format: vertex_format(attribute.format),
            offset: u64::from(attribute.offset),
            shader_location: attribute.location,
        })
        .collect();
    Ok(VertexLayoutSpec::new(vec![
        VertexBufferSpec {
            stride: u64::from(format.stride),
            step: wgpu::VertexStepMode::Vertex,
            attributes,
        },
        VertexBufferSpec {
            stride: DRAW_INSTANCE_STRIDE,
            step: wgpu::VertexStepMode::Instance,
            attributes: instance.to_vec(),
        },
    ]))
}

fn vertex_format(format: AttributeFormat) -> wgpu::VertexFormat {
    match format {
        AttributeFormat::Sint16x2 => wgpu::VertexFormat::Sint16x2,
        AttributeFormat::Sint16x4 => wgpu::VertexFormat::Sint16x4,
        AttributeFormat::Unorm8x4 => wgpu::VertexFormat::Unorm8x4,
        AttributeFormat::Snorm8x4 => wgpu::VertexFormat::Snorm8x4,
        AttributeFormat::Uint8x4 => wgpu::VertexFormat::Uint8x4,
        AttributeFormat::Float32 => wgpu::VertexFormat::Float32,
        AttributeFormat::Float32x2 => wgpu::VertexFormat::Float32x2,
        AttributeFormat::Float32x3 => wgpu::VertexFormat::Float32x3,
        AttributeFormat::Float32x4 => wgpu::VertexFormat::Float32x4,
        AttributeFormat::Uint32 => wgpu::VertexFormat::Uint32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_render_plan::DeclaredAttribute;

    fn format(location: u32) -> DeclaredVertexFormat {
        DeclaredVertexFormat {
            name: "game-position".into(),
            stride: 12,
            attributes: vec![DeclaredAttribute {
                location,
                offset: 0,
                format: AttributeFormat::Float32x3,
            }],
        }
    }

    #[test]
    fn declared_vertex_and_static_instance_streams_are_composed() {
        let layout = declared_layout(&format(0)).unwrap();
        let buffers = layout.buffers();
        assert_eq!(buffers[0].stride, 12);
        assert_eq!(buffers[0].attributes.len(), 1);
        assert_eq!(
            buffers[0].attributes[0].format,
            wgpu::VertexFormat::Float32x3
        );
        assert_eq!(buffers[1].stride, DRAW_INSTANCE_STRIDE);
        assert_eq!(buffers[1].attributes, draw_instance_attributes());
    }

    #[test]
    fn declared_vertex_stream_cannot_reuse_an_engine_instance_location() {
        let collision = draw_instance_attributes()[0].shader_location;
        assert!(matches!(
            declared_layout(&format(collision)),
            Err(ProgramError::UnsupportedState { what })
                if what.contains("declared vertex format")
        ));
    }
}
