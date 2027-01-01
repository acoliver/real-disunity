use std::collections::BTreeSet;

use worldrunner_render_plan::{AttributeFormat, DeclaredVertexFormat};
use worldrunner_render_program::runtime::{VertexBufferSpec, VertexLayoutSpec};

use crate::geometry::{DRAW_INSTANCE_STRIDE, draw_instance_attributes};
use crate::object::{InstanceStreams, RecordStream};

#[derive(Debug)]
pub(super) struct StreamLayoutFault {
    pub field: String,
    pub reason: String,
}

pub(super) fn declared_layout(
    format: &DeclaredVertexFormat,
    streams: &InstanceStreams,
) -> Result<VertexLayoutSpec, StreamLayoutFault> {
    if format.skinned && streams.groups_only() {
        return Err(StreamLayoutFault {
            field: "instance streams".into(),
            reason: "skinned declared formats require engine instance streams for skin descriptors"
                .into(),
        });
    }
    let mut locations = BTreeSet::new();
    let mut buffers = vec![VertexBufferSpec {
        stride: u64::from(format.stride),
        step: wgpu::VertexStepMode::Vertex,
        attributes: format
            .attributes
            .iter()
            .map(|attribute| wgpu::VertexAttribute {
                format: vertex_format(attribute.format),
                offset: u64::from(attribute.offset),
                shader_location: attribute.location,
            })
            .collect(),
    }];
    validate_vertex_attributes(format, &mut locations)?;
    if matches!(
        streams,
        InstanceStreams::Engine | InstanceStreams::EngineAndRecords(_)
    ) {
        let engine = draw_instance_attributes();
        for item in &engine {
            add_location(&mut locations, item.shader_location, "engine instance")?;
        }
        buffers.push(VertexBufferSpec {
            stride: DRAW_INSTANCE_STRIDE,
            step: wgpu::VertexStepMode::Instance,
            attributes: engine.to_vec(),
        });
    }
    if format.skinned {
        let skin = crate::skinning::skin_instance_attributes();
        for item in &skin {
            add_location(&mut locations, item.shader_location, "skin instance")?;
        }
        buffers.push(VertexBufferSpec {
            stride: crate::skinning::SKIN_INSTANCE_BYTES as u64,
            step: wgpu::VertexStepMode::Instance,
            attributes: skin.to_vec(),
        });
    }
    if let InstanceStreams::Records(records) | InstanceStreams::EngineAndRecords(records) = streams
    {
        record_buffer(records, &mut locations, &mut buffers)?;
    }
    Ok(VertexLayoutSpec::new(buffers))
}

fn validate_vertex_attributes(
    format: &DeclaredVertexFormat,
    locations: &mut BTreeSet<u32>,
) -> Result<(), StreamLayoutFault> {
    if !format.stride.is_multiple_of(4) {
        return Err(StreamLayoutFault {
            field: "vertex stride".into(),
            reason: format!("stride {} is not a multiple of four", format.stride),
        });
    }
    for attribute in &format.attributes {
        add_location(locations, attribute.location, &format.name)?;
        let size = vertex_format(attribute.format).size();
        let alignment = 4_u64.min(size);
        if !u64::from(attribute.offset).is_multiple_of(alignment)
            || u64::from(attribute.offset)
                .checked_add(size)
                .is_none_or(|end| end > u64::from(format.stride))
        {
            return Err(StreamLayoutFault {
                field: format!("{} at location {}", format.name, attribute.location),
                reason: "offset is misaligned or extends past stride".into(),
            });
        }
    }
    Ok(())
}

fn add_location(
    locations: &mut BTreeSet<u32>,
    location: u32,
    field: &str,
) -> Result<(), StreamLayoutFault> {
    if locations.insert(location) {
        Ok(())
    } else {
        Err(StreamLayoutFault {
            field: format!("{field} at location {location}"),
            reason: "duplicates a shader location".into(),
        })
    }
}

fn record_buffer(
    records: &RecordStream,
    locations: &mut BTreeSet<u32>,
    buffers: &mut Vec<VertexBufferSpec>,
) -> Result<(), StreamLayoutFault> {
    if records.stride == 0 || !records.stride.is_multiple_of(4) {
        return Err(StreamLayoutFault {
            field: "record stride".into(),
            reason: format!(
                "stride {} must be nonzero and divisible by four",
                records.stride
            ),
        });
    }
    for field in &records.fields {
        add_location(locations, field.location, &field.name)?;
        let alignment = 4_u64.min(field.format.size());
        if !field.offset.is_multiple_of(alignment)
            || field
                .offset
                .checked_add(field.format.size())
                .is_none_or(|end| end > u64::from(records.stride))
        {
            return Err(StreamLayoutFault {
                field: field.name.clone(),
                reason: format!(
                    "location {} has a misaligned offset or extends past stride",
                    field.location
                ),
            });
        }
    }
    buffers.push(VertexBufferSpec {
        stride: u64::from(records.stride),
        step: wgpu::VertexStepMode::Instance,
        attributes: records
            .fields
            .iter()
            .map(|field| wgpu::VertexAttribute {
                format: field.format,
                offset: field.offset,
                shader_location: field.location,
            })
            .collect(),
    });
    Ok(())
}

pub(crate) fn vertex_format(format: AttributeFormat) -> wgpu::VertexFormat {
    match format {
        AttributeFormat::Sint16x2 => wgpu::VertexFormat::Sint16x2,
        AttributeFormat::Sint16x4 => wgpu::VertexFormat::Sint16x4,
        AttributeFormat::Unorm8x2 => wgpu::VertexFormat::Unorm8x2,
        AttributeFormat::Unorm8x4 => wgpu::VertexFormat::Unorm8x4,
        AttributeFormat::Snorm8x4 => wgpu::VertexFormat::Snorm8x4,
        AttributeFormat::Uint8x4 => wgpu::VertexFormat::Uint8x4,
        AttributeFormat::Float32 => wgpu::VertexFormat::Float32,
        AttributeFormat::Float32x2 => wgpu::VertexFormat::Float32x2,
        AttributeFormat::Float32x3 => wgpu::VertexFormat::Float32x3,
        AttributeFormat::Float32x4 => wgpu::VertexFormat::Float32x4,
        AttributeFormat::Uint32 => wgpu::VertexFormat::Uint32,
        AttributeFormat::Uint32x2 => wgpu::VertexFormat::Uint32x2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_render_plan::DeclaredAttribute;

    fn format(location: u32) -> DeclaredVertexFormat {
        DeclaredVertexFormat {
            name: "game-position".into(),
            skinned: false,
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
        let layout = declared_layout(&format(0), &InstanceStreams::Engine).unwrap();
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
        assert!(
            declared_layout(&format(collision), &InstanceStreams::Engine)
                .unwrap_err()
                .field
                .contains(&collision.to_string())
        );
    }
}

#[test]
fn packed_rg_attribute_maps_to_two_channel_normalized_vertex_format() {
    use worldrunner_render_plan::DeclaredAttribute;

    let format = DeclaredVertexFormat {
        name: "packed-colour".into(),
        skinned: false,
        stride: 24,
        attributes: vec![
            DeclaredAttribute {
                location: 0,
                offset: 0,
                format: AttributeFormat::Float32x3,
            },
            DeclaredAttribute {
                location: 2,
                offset: 20,
                format: AttributeFormat::Unorm8x2,
            },
        ],
    };
    let layout = declared_layout(
        &format,
        &InstanceStreams::Records(RecordStream {
            stride: 4,
            fields: Vec::new(),
        }),
    )
    .unwrap();
    assert_eq!(
        layout.buffers()[0].attributes[1].format,
        wgpu::VertexFormat::Unorm8x2
    );
}
#[cfg(test)]
mod streams;
