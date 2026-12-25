use super::*;
use crate::object::{InstanceStreams, RecordField, RecordStream};

fn format(attributes: Vec<worldrunner_render_plan::DeclaredAttribute>) -> DeclaredVertexFormat {
    DeclaredVertexFormat {
        name: "stream-test".into(),
        skinned: false,
        stride: 12,
        attributes,
    }
}

fn attribute(
    location: u32,
    offset: u32,
    format: AttributeFormat,
) -> worldrunner_render_plan::DeclaredAttribute {
    worldrunner_render_plan::DeclaredAttribute {
        location,
        offset,
        format,
    }
}

fn records(fields: Vec<RecordField>) -> RecordStream {
    RecordStream { stride: 16, fields }
}

fn field(name: &str, location: u32, offset: u64, format: wgpu::VertexFormat) -> RecordField {
    RecordField {
        name: name.into(),
        location,
        offset,
        format,
    }
}

#[test]
fn records_preserve_corner_uv_and_locations_two_through_ten() {
    let fields = (2..=10)
        .map(|location| field("packed", location, 0, wgpu::VertexFormat::Uint8x2))
        .collect();
    let layout = declared_layout(
        &format(vec![attribute(1, 0, AttributeFormat::Float32x3)]),
        &InstanceStreams::Records(records(fields)),
    )
    .unwrap();
    assert_eq!(
        layout.buffers()[1]
            .attributes
            .iter()
            .map(|item| item.shader_location)
            .collect::<Vec<_>>(),
        (2..=10).collect::<Vec<_>>()
    );
}

#[test]
fn engine_and_records_name_the_colliding_engine_location() {
    let location = draw_instance_attributes()[0].shader_location;
    let result = declared_layout(
        &format(vec![attribute(0, 0, AttributeFormat::Float32x3)]),
        &InstanceStreams::EngineAndRecords(records(vec![field(
            "corner_uv",
            location,
            0,
            wgpu::VertexFormat::Float32x2,
        )])),
    );
    assert!(
        result.unwrap_err().field.contains(&location.to_string()),
        "collision must name location {location}"
    );
}

#[test]
fn duplicate_vertex_record_and_cross_buffer_locations_are_refused() {
    let vertex_duplicate = format(vec![
        attribute(0, 0, AttributeFormat::Float32x3),
        attribute(0, 4, AttributeFormat::Float32),
    ]);
    assert!(
        declared_layout(
            &vertex_duplicate,
            &InstanceStreams::Records(records(vec![field(
                "record",
                1,
                0,
                wgpu::VertexFormat::Float32
            )]))
        )
        .is_err()
    );
    assert!(
        declared_layout(
            &format(vec![attribute(0, 0, AttributeFormat::Float32x3)]),
            &InstanceStreams::Records(records(vec![
                field("a", 1, 0, wgpu::VertexFormat::Float32),
                field("b", 1, 4, wgpu::VertexFormat::Float32)
            ]))
        )
        .is_err()
    );
    assert!(
        declared_layout(
            &format(vec![attribute(0, 0, AttributeFormat::Float32x3)]),
            &InstanceStreams::Records(records(vec![field(
                "record",
                0,
                0,
                wgpu::VertexFormat::Float32
            )]))
        )
        .is_err()
    );
}

#[test]
fn record_field_alignment_stride_and_extent_are_validated() {
    let cases = [
        RecordStream {
            stride: 0,
            fields: vec![],
        },
        RecordStream {
            stride: 14,
            fields: vec![],
        },
        records(vec![field("misaligned", 1, 1, wgpu::VertexFormat::Float32)]),
        records(vec![field("past-end", 1, 14, wgpu::VertexFormat::Float32)]),
    ];
    for record in cases {
        assert!(
            declared_layout(
                &format(vec![attribute(0, 0, AttributeFormat::Float32x3)]),
                &InstanceStreams::Records(record)
            )
            .is_err()
        );
    }
}

#[test]
fn skinned_declared_layout_adds_skin_stream_after_engine_instances() {
    let skinned = DeclaredVertexFormat {
        skinned: true,
        ..format(vec![attribute(0, 0, AttributeFormat::Float32x3)])
    };
    for streams in [
        InstanceStreams::Engine,
        InstanceStreams::EngineAndRecords(records(vec![field(
            "game-record",
            16,
            0,
            wgpu::VertexFormat::Float32,
        )])),
    ] {
        let buffers = declared_layout(&skinned, &streams).unwrap();
        assert_eq!(
            buffers.buffers()[2].stride,
            crate::skinning::SKIN_INSTANCE_BYTES as u64
        );
        assert!(
            buffers.buffers()[2]
                .attributes
                .iter()
                .any(|item| item.shader_location == 15)
        );
        if buffers.buffers().len() == 4 {
            assert_eq!(buffers.buffers()[3].attributes[0].shader_location, 16);
        }
    }
}

#[test]
fn skinned_declared_format_refuses_records_only_streams() {
    let skinned = DeclaredVertexFormat {
        skinned: true,
        ..format(vec![attribute(0, 0, AttributeFormat::Float32x3)])
    };
    let error = declared_layout(
        &skinned,
        &InstanceStreams::Records(records(vec![field(
            "game-record",
            16,
            0,
            wgpu::VertexFormat::Float32,
        )])),
    )
    .unwrap_err();
    assert!(error.reason.contains("require engine instance streams"));
}

#[test]
fn skinned_declared_format_refuses_location_15_collision() {
    let skinned = |location| DeclaredVertexFormat {
        skinned: true,
        ..format(vec![attribute(location, 0, AttributeFormat::Float32x3)])
    };
    let vertex = declared_layout(&skinned(15), &InstanceStreams::Engine).unwrap_err();
    assert!(vertex.field.contains("15"));
    let record = declared_layout(
        &skinned(0),
        &InstanceStreams::EngineAndRecords(records(vec![field(
            "game-record",
            15,
            0,
            wgpu::VertexFormat::Float32,
        )])),
    )
    .unwrap_err();
    assert!(record.field.contains("15"));
}
