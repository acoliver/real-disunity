use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, VertexInputKind,
};
use worldrunner_render_program::runtime::VertexLayoutSpec;

use super::GameProgramError;
use crate::object::GameMaterialProgram;
use crate::object::declared_layout::StreamLayoutFault;

pub(super) fn stream_layout_error(
    format: u16,
    program: &GameMaterialProgram,
    fault: StreamLayoutFault,
) -> GameProgramError {
    GameProgramError::StreamLayout {
        format,
        slot: None,
        entry_point: program.stages.vertex.entry_point.clone(),
        field: fault.field,
        reason: fault.reason,
    }
}

pub(super) fn validate_device_layout(
    format_id: u16,
    program: &GameMaterialProgram,
    layout: &VertexLayoutSpec,
    limits: &wgpu::Limits,
) -> Result<(), GameProgramError> {
    let fail = |field: String, reason: String| GameProgramError::StreamLayout {
        format: format_id,
        slot: None,
        entry_point: program.stages.vertex.entry_point.clone(),
        field,
        reason,
    };
    let buffers = layout.buffers();
    if buffers.len() > limits.max_vertex_buffers as usize {
        return Err(fail(
            "buffers".into(),
            format!(
                "{} buffers exceed device limit {}",
                buffers.len(),
                limits.max_vertex_buffers
            ),
        ));
    }
    let count: usize = buffers.iter().map(|buffer| buffer.attributes.len()).sum();
    if count > limits.max_vertex_attributes as usize {
        return Err(fail(
            "attributes".into(),
            format!(
                "{count} attributes exceed device limit {}",
                limits.max_vertex_attributes
            ),
        ));
    }
    for buffer in buffers {
        if buffer.stride > u64::from(limits.max_vertex_buffer_array_stride) {
            return Err(fail(
                "stride".into(),
                format!(
                    "stride {} exceeds device limit {}",
                    buffer.stride, limits.max_vertex_buffer_array_stride
                ),
            ));
        }
        for attribute in &buffer.attributes {
            if attribute.shader_location >= limits.max_vertex_attributes {
                return Err(fail(
                    format!("location {}", attribute.shader_location),
                    format!(
                        "location exceeds device limit {}",
                        limits.max_vertex_attributes
                    ),
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn validate_stage_inputs(
    format_id: u16,
    slot: Option<usize>,
    stage: &StageModule,
    layout: &VertexLayoutSpec,
) -> Result<(), GameProgramError> {
    if stage.kind != StageKind::Vertex {
        return Ok(());
    }
    let program =
        StageProgram::new(stage.clone(), StageDeclarations::default()).map_err(|error| {
            GameProgramError::VertexInput {
                format: format_id,
                slot,
                entry_point: stage.entry_point.clone(),
                field: "entry point".into(),
                reason: error.to_string(),
            }
        })?;
    let attributes: Vec<_> = layout
        .buffers()
        .iter()
        .flat_map(|buffer| &buffer.attributes)
        .collect();
    for input in program.vertex_inputs() {
        let field = input
            .name
            .clone()
            .unwrap_or_else(|| format!("location {}", input.location));
        let Some(attribute) = attributes
            .iter()
            .find(|attribute| attribute.shader_location == input.location)
        else {
            return Err(GameProgramError::VertexInput {
                format: format_id,
                slot,
                entry_point: stage.entry_point.clone(),
                field,
                reason: format!("no vertex attribute supplies location {}", input.location),
            });
        };
        if vertex_scalar_kind(attribute.format) != input.kind {
            return Err(GameProgramError::VertexInput {
                format: format_id,
                slot,
                entry_point: stage.entry_point.clone(),
                field,
                reason: format!(
                    "location {} has {:?} input kind and {:?} supplied kind",
                    input.location,
                    input.kind,
                    vertex_scalar_kind(attribute.format)
                ),
            });
        }
    }
    Ok(())
}

fn vertex_scalar_kind(format: wgpu::VertexFormat) -> VertexInputKind {
    match format {
        wgpu::VertexFormat::Sint8
        | wgpu::VertexFormat::Sint8x2
        | wgpu::VertexFormat::Sint8x4
        | wgpu::VertexFormat::Sint16
        | wgpu::VertexFormat::Sint16x2
        | wgpu::VertexFormat::Sint16x4
        | wgpu::VertexFormat::Sint32
        | wgpu::VertexFormat::Sint32x2
        | wgpu::VertexFormat::Sint32x3
        | wgpu::VertexFormat::Sint32x4 => VertexInputKind::Sint,
        wgpu::VertexFormat::Uint8
        | wgpu::VertexFormat::Uint8x2
        | wgpu::VertexFormat::Uint8x4
        | wgpu::VertexFormat::Uint16
        | wgpu::VertexFormat::Uint16x2
        | wgpu::VertexFormat::Uint16x4
        | wgpu::VertexFormat::Uint32
        | wgpu::VertexFormat::Uint32x2
        | wgpu::VertexFormat::Uint32x3
        | wgpu::VertexFormat::Uint32x4 => VertexInputKind::Uint,
        _ => VertexInputKind::Float,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program() -> GameMaterialProgram {
        let source = worldrunner_render_program::module::StageSource::Wgsl(
            "@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }".into(),
        );
        GameMaterialProgram::new(
            0,
            crate::object::GameStageSources::new(
                StageModule {
                    source: source.clone(),
                    entry_point: "vs".into(),
                    kind: StageKind::Vertex,
                },
                StageModule {
                    source,
                    entry_point: "vs".into(),
                    kind: StageKind::Vertex,
                },
                None,
            ),
        )
    }

    fn layout(stride: u64, count: usize, first: u32) -> VertexLayoutSpec {
        VertexLayoutSpec::new(vec![
            worldrunner_render_program::runtime::VertexBufferSpec {
                stride,
                step: wgpu::VertexStepMode::Vertex,
                attributes: (0..count)
                    .map(|index| wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32,
                        offset: 0,
                        shader_location: first + u32::try_from(index).unwrap(),
                    })
                    .collect(),
            },
        ])
    }

    fn limits() -> wgpu::Limits {
        wgpu::Limits::default()
    }

    fn assert_error(
        error: GameProgramError,
        stream: bool,
        format: u16,
        slot: Option<usize>,
        field: &str,
        reason: &str,
    ) {
        let (actual_stream, actual_format, actual_slot, entry_point, actual_field, actual_reason) =
            match error {
                GameProgramError::StreamLayout {
                    format,
                    slot,
                    entry_point,
                    field,
                    reason,
                } => (true, format, slot, entry_point, field, reason),
                GameProgramError::VertexInput {
                    format,
                    slot,
                    entry_point,
                    field,
                    reason,
                } => (false, format, slot, entry_point, field, reason),
                other => panic!("unexpected game program error: {other:?}"),
            };
        assert_eq!(actual_stream, stream);
        assert_eq!(actual_format, format);
        assert_eq!(actual_slot, slot);
        assert_eq!(entry_point, "vs");
        assert_eq!(actual_field, field);
        assert!(
            actual_reason.contains(reason),
            "{actual_reason:?} lacks {reason:?}"
        );
    }

    #[test]
    fn declared_rejects_stride_over_device_limit() {
        let mut device_limits = limits();
        device_limits.max_vertex_buffer_array_stride = 8;
        assert_error(
            validate_device_layout(0, &program(), &layout(12, 1, 0), &device_limits).unwrap_err(),
            true,
            0,
            None,
            "stride",
            "device limit",
        );
    }

    #[test]
    fn declared_rejects_location_over_device_limit() {
        let mut device_limits = limits();
        device_limits.max_vertex_attributes = 2;
        assert_error(
            validate_device_layout(0, &program(), &layout(4, 1, 2), &device_limits).unwrap_err(),
            true,
            0,
            None,
            "location 2",
            "device limit",
        );
    }

    #[test]
    fn declared_rejects_buffer_count_over_device_limit() {
        let mut device_limits = limits();
        device_limits.max_vertex_buffers = 1;
        let combined = VertexLayoutSpec::new(vec![
            worldrunner_render_program::runtime::VertexBufferSpec {
                stride: 4,
                step: wgpu::VertexStepMode::Vertex,
                attributes: vec![],
            },
            worldrunner_render_program::runtime::VertexBufferSpec {
                stride: 4,
                step: wgpu::VertexStepMode::Instance,
                attributes: vec![],
            },
        ]);
        assert_error(
            validate_device_layout(0, &program(), &combined, &device_limits).unwrap_err(),
            true,
            0,
            None,
            "buffers",
            "device limit",
        );
    }

    #[test]
    fn declared_rejects_attribute_count_over_device_limit() {
        let mut device_limits = limits();
        device_limits.max_vertex_attributes = 1;
        assert_error(
            validate_device_layout(0, &program(), &layout(4, 2, 0), &device_limits).unwrap_err(),
            true,
            0,
            None,
            "attributes",
            "device limit",
        );
    }

    fn input_stage(value_type: &str) -> StageModule {
        StageModule {
            source: worldrunner_render_program::module::StageSource::Wgsl(format!("@vertex fn vs(@location(0) value: {value_type}) -> @builtin(position) vec4<f32> {{ return vec4<f32>(0.0); }}").into()),
            entry_point: "vs".into(),
            kind: StageKind::Vertex,
        }
    }

    fn input_layout(format: wgpu::VertexFormat) -> VertexLayoutSpec {
        VertexLayoutSpec::new(vec![
            worldrunner_render_program::runtime::VertexBufferSpec {
                stride: format.size(),
                step: wgpu::VertexStepMode::Vertex,
                attributes: vec![wgpu::VertexAttribute {
                    format,
                    offset: 0,
                    shader_location: 0,
                }],
            },
        ])
    }

    #[test]
    fn declared_accepts_different_input_and_attribute_component_counts() {
        for (shader_type, format) in [
            ("vec4<f32>", wgpu::VertexFormat::Float32x3),
            ("vec2<f32>", wgpu::VertexFormat::Float32x4),
        ] {
            assert!(
                validate_stage_inputs(0, None, &input_stage(shader_type), &input_layout(format))
                    .is_ok()
            );
        }
    }

    #[test]
    fn declared_refuses_missing_and_mismatched_vertex_suppliers() {
        let missing = VertexLayoutSpec::new(vec![]);
        assert_error(
            validate_stage_inputs(0, None, &input_stage("vec2<f32>"), &missing).unwrap_err(),
            false,
            0,
            None,
            "value",
            "location 0",
        );
        assert_error(
            validate_stage_inputs(
                0,
                None,
                &input_stage("vec2<f32>"),
                &input_layout(wgpu::VertexFormat::Uint32x2),
            )
            .unwrap_err(),
            false,
            0,
            None,
            "value",
            "location 0",
        );
    }

    #[test]
    fn declared_checks_integer_vertex_formats_by_scalar_kind() {
        assert!(
            validate_stage_inputs(
                0,
                None,
                &input_stage("vec4<u32>"),
                &input_layout(wgpu::VertexFormat::Uint32x4),
            )
            .is_ok()
        );
        assert!(
            validate_stage_inputs(
                0,
                None,
                &input_stage("vec2<i32>"),
                &input_layout(wgpu::VertexFormat::Sint32x2),
            )
            .is_ok()
        );
        assert_error(
            validate_stage_inputs(
                0,
                None,
                &input_stage("vec4<f32>"),
                &input_layout(wgpu::VertexFormat::Uint32x4),
            )
            .unwrap_err(),
            false,
            0,
            None,
            "value",
            "location 0",
        );
    }

    #[test]
    fn declared_slot_variant_input_errors_name_the_material_slot() {
        let error = validate_stage_inputs(
            0,
            Some(7),
            &input_stage("vec2<f32>"),
            &VertexLayoutSpec::new(vec![]),
        )
        .unwrap_err();
        assert_error(error, false, 0, Some(7), "value", "location 0");
        assert!(
            validate_stage_inputs(
                0,
                Some(7),
                &input_stage("vec2<f32>"),
                &VertexLayoutSpec::new(vec![])
            )
            .unwrap_err()
            .to_string()
            .contains("material slot 7")
        );
    }

    #[test]
    fn declared_shared_stage_errors_name_shared_stages() {
        let mut device_limits = limits();
        device_limits.max_vertex_buffer_array_stride = 8;
        let error =
            validate_device_layout(0, &program(), &layout(12, 1, 0), &device_limits).unwrap_err();
        assert!(error.to_string().contains("material slot shared stages"));
    }

    #[test]
    fn declared_normalized_fields_supply_float_inputs() {
        assert!(
            validate_stage_inputs(
                0,
                None,
                &input_stage("vec4<f32>"),
                &input_layout(wgpu::VertexFormat::Unorm8x4),
            )
            .is_ok()
        );
    }
}
