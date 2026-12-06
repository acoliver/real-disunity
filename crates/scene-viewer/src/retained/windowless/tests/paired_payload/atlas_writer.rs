use std::ops::Range;

use worldrunner_render_post::contracts::{CheckedDraw, ContractError};
#[cfg(test)]
use worldrunner_render_program::ids::TextureId;
#[cfg(test)]
use worldrunner_render_program::unity::offscreen::OffscreenOperations;

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum AtlasWriterError {
    DrawCreation(ContractError),
    DrawAttestation,
    OriginalClear(&'static str),
}

#[cfg(test)]
#[derive(Clone)]
pub(in crate::retained::windowless::tests::paired_payload) struct AuthoredAtlasDrawExpectation {
    pub pipeline: wgpu::RenderPipeline,
    pub attestation: (Range<u32>, Range<u32>),
}

pub(super) fn exact_draw_identity<P: PartialEq, A: PartialEq>(
    observed_pipeline: &P,
    checked_pipeline: &P,
    expected_pipeline: &P,
    observed_attestation: Option<&A>,
    expected_attestation: &A,
) -> bool {
    observed_pipeline == expected_pipeline
        && checked_pipeline == expected_pipeline
        && observed_attestation == Some(expected_attestation)
}

/// Fills the existing clear pass with a binding-free draw over the physical atlas rows.
pub(super) fn asymmetric_draw(device: &wgpu::Device) -> Result<CheckedDraw, ContractError> {
    checked_fullscreen_draw(
        device,
        "paired asymmetric atlas writer",
        include_str!("atlas_writer.wgsl"),
    )
}

/// Replaces the original clear using only this module's distinct opaque-yellow shader.
/// The metadata identifying the original record and atlas comes from the caller independently.
#[cfg(test)]
pub(super) fn replace_authored_yellow_clear(
    device: &wgpu::Device,
    operations: &mut OffscreenOperations,
    record_index: usize,
    texture: TextureId,
    backing: &wgpu::Texture,
) -> Result<AuthoredAtlasDrawExpectation, AtlasWriterError> {
    let draw = checked_fullscreen_draw(
        device,
        "paired authored yellow atlas writer",
        include_str!("yellow_atlas_writer.wgsl"),
    )
    .map_err(AtlasWriterError::DrawCreation)?;
    let attestation = draw
        .checked_atlas_attestation()
        .ok_or(AtlasWriterError::DrawAttestation)?;
    let expectation = AuthoredAtlasDrawExpectation {
        pipeline: draw.pipeline_identity(),
        attestation,
    };
    operations
        .replace_authored_atlas_clear(record_index, texture, backing, draw)
        .map_err(AtlasWriterError::OriginalClear)?;
    Ok(expectation)
}

fn checked_fullscreen_draw(
    device: &wgpu::Device,
    label: &'static str,
    shader: &'static str,
) -> Result<CheckedDraw, ContractError> {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    let targets = [Some(wgpu::ColorTargetState {
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    })];
    CheckedDraw::new(
        device,
        &wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        },
        Vec::new(),
        0..3,
        0..1,
    )
}

#[cfg(test)]
mod tests {
    const YELLOW_SHADER: &str = include_str!("yellow_atlas_writer.wgsl");
    const ASYMMETRIC_SHADER: &str = include_str!("atlas_writer.wgsl");

    #[test]
    fn authored_shader_is_binding_free_fullscreen_opaque_linear_yellow() {
        assert!(YELLOW_SHADER.contains("@vertex"));
        assert!(
            YELLOW_SHADER.contains("array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0))")
        );
        assert!(YELLOW_SHADER.contains("@fragment"));
        assert!(YELLOW_SHADER.contains("return vec4f(1.0, 1.0, 0.0, 1.0);"));
        assert!(!YELLOW_SHADER.contains("@group"));
        assert!(!YELLOW_SHADER.contains("@binding"));
        assert_ne!(YELLOW_SHADER, ASYMMETRIC_SHADER);
    }

    #[test]
    fn retained_draw_identity_requires_exact_pipeline_and_descriptor_attestation() {
        let pipeline = 41;
        let equivalent_pipeline = 42;
        let attestation = (0..3, 0..1);
        assert!(super::exact_draw_identity(
            &pipeline,
            &pipeline,
            &pipeline,
            Some(&attestation),
            &attestation,
        ));
        assert!(!super::exact_draw_identity(
            &equivalent_pipeline,
            &pipeline,
            &pipeline,
            Some(&attestation),
            &attestation,
        ));
        assert!(!super::exact_draw_identity(
            &pipeline,
            &pipeline,
            &pipeline,
            None::<&(std::ops::Range<u32>, std::ops::Range<u32>)>,
            &attestation,
        ));
        assert!(!super::exact_draw_identity(
            &pipeline,
            &pipeline,
            &pipeline,
            Some(&(0..6, 0..1)),
            &attestation,
        ));
    }
}
