//! Which operation leaves the contents of a cell, for passes that attach it without writing it.

use worldrunner_render_post::contracts::{CheckedDraw, CheckedView, TypedWork};
use worldrunner_render_post::{AttachmentLoad, ResourceRef};

use super::terminal_writer_tests::color_then_depth_clear_frame;
use super::{Rig, SCREEN};
use crate::unity::offscreen::OffscreenError;

const SHADER: &str = "
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u), f32(i >> 1u), 0.5, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }";

/// A draw with an empty colour write mask that writes depth.
fn depth_only_draw(
    device: &wgpu::Device,
    color: wgpu::TextureFormat,
    depth: wgpu::TextureFormat,
) -> CheckedDraw {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let descriptor = wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: color,
                blend: None,
                write_mask: wgpu::ColorWrites::empty(),
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    };
    CheckedDraw::new(device, &descriptor, Vec::new(), 0..3, 0..1).expect("depth only draw")
}

#[test]
fn a_masked_draw_takes_over_the_depth_it_writes_and_leaves_the_colour_writer() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("admission frame");
    let mut operations = rig
        .state
        .build(
            &mut rig.runtime,
            &rig.arena,
            &color_then_depth_clear_frame(),
        )
        .expect("color and depth clears build");
    let clear_id = operations.operations()[0].id;
    let draw_id = operations.operations()[1].id;
    let TypedWork::Draws { pass, draws } = &mut operations.operations[1].work else {
        panic!("the depth clear is a raster operation");
    };
    let color = pass.colors[0]
        .as_ref()
        .expect("colour attachment")
        .view
        .clone();
    let attachment = pass.depth.as_mut().expect("depth attachment");
    attachment.load = AttachmentLoad::Load;
    attachment.before = Some(attachment.view.version() - 1);
    let depth = attachment.view.clone();
    std::sync::Arc::make_mut(draws).push(depth_only_draw(
        &rig.device,
        color.format(),
        depth.format(),
    ));

    let admitted = operations
        .into_pending()
        .admit(&frame)
        .expect("admit the masked draw");
    let writer = |view: &CheckedView| {
        admitted
            .texture_writer(view.view().texture(), 0, 0)
            .expect("the cell has a writer")
            .operation()
    };
    assert_eq!(writer(&depth), draw_id);
    assert_eq!(writer(&color), clear_id);
}

#[test]
fn an_export_is_refused_when_a_pass_only_loads_and_stores_the_cell() {
    let mut rig = Rig::new();
    let mut frame = color_then_depth_clear_frame();
    frame.records.remove(0);
    let mut operations = rig
        .state
        .build(&mut rig.runtime, &rig.arena, &frame)
        .expect("depth clear builds");

    let refused = operations.export(SCREEN, 0, 0, ResourceRef::new("screen"));

    assert!(matches!(refused, Err(OffscreenError::NotWritten { .. })));
}
