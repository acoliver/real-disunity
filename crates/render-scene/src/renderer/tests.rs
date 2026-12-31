//! Tests for pipeline and depth attachment creation.
//!
//! These exist to make the driver arbitrate a disagreement it is uniquely able
//! to see. Every other module in this crate states what the GPU state should
//! be; only pipeline creation compares those statements against the compiled
//! shader. So the assertions here are almost all "wgpu raised no validation
//! error", which is not a weak assertion in this one place: it means the bind
//! group layouts, the vertex attribute locations, the buffer strides, the
//! entry point names and the WGSL all describe the same program.

use crate::terrain::program::RuntimeTarget;
use pollster;
use wgpu::{BufferDescriptor, BufferUsages, Device, ErrorFilter, TextureFormat};

use super::ScenePipelines;
use crate::device::GpuContext;
use crate::frame::FRAME_UNIFORM_BYTES;
use crate::pipeline::PipelineKey;
use crate::renderer::{ScenePipelineOptions, depth_texture};
use crate::view::Viewport;

/// The colour format the governed capture target uses.
const COLOR_FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;

fn context() -> GpuContext {
    GpuContext::shared_for_test().expect("GPU acceptance requires a real adapter with BC support")
}

/// Runs `body` inside a validation error scope and returns what wgpu raised.
fn validation_error<T>(device: &Device, body: impl FnOnce() -> T) -> (T, Option<wgpu::Error>) {
    let scope = device.push_error_scope(ErrorFilter::Validation);
    let value = body();
    (value, pollster::block_on(scope.pop()))
}

#[test]
fn every_pipeline_variant_compiles_against_the_declared_layout() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();

    let (pipelines, error) = validation_error(device, || {
        ScenePipelines::new(device, ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap()
    });

    assert!(
        error.is_none(),
        "the declared bind group layouts, vertex attributes and entry points \
         must match the shader: {error:?}"
    );
    // Each key's object program registers against the declared layouts. Whether the 32 keys stay
    // distinct is `object::program_tests::the_features_of_a_key_name_its_axes_and_are_distinct`.
    let objects = pipelines.object_context();
    let ((), error) = validation_error(device, || {
        objects.family().with_objects(
            RuntimeTarget {
                device,
                authority: context.submission(),
            },
            |runtime| {
                for key in PipelineKey::ALL {
                    objects
                        .program(runtime, key, crate::object::layout::GeometryLayout::Static)
                        .unwrap_or_else(|error| panic!("{key:?}: {error}"));
                }
            },
        );
    });
    assert!(error.is_none(), "the object programs: {error:?}");
}

#[test]
fn the_frame_layout_the_pipelines_expose_accepts_the_frame_uniform() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let pipelines =
        ScenePipelines::new(device, ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();

    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("frame"),
        size: FRAME_UNIFORM_BYTES as u64,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    // The pipelines were built from these layouts, so a bind group the layout
    // accepts is one the pipeline will accept at draw time. Checking it here
    // ties the layout the upload module declares to the one the shader was
    // actually compiled against, rather than to a second copy that happens to
    // look the same.
    let (_group, error) = validation_error(device, || {
        crate::draw::decals::empty_group(device, pipelines.frame_layout(), &buffer)
    });

    assert!(
        error.is_none(),
        "the frame uniform must satisfy the layout the pipelines were built \
         from: {error:?}"
    );
}

#[test]
fn scene_depth_counts_while_the_texture_lives() {
    use worldrunner_render_gpu::census::{ResourceClass, texture_bytes};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let before = census.snapshot();
    let depth = depth_texture(
        context.device(),
        &census,
        Viewport {
            width: 64,
            height: 32,
        },
    )
    .unwrap();
    let snapshot = census.snapshot();
    assert_eq!(
        snapshot.get(ResourceClass::RenderTarget) - before.get(ResourceClass::RenderTarget),
        texture_bytes(&depth),
        "the scene depth counts as a render target"
    );
    assert!(
        snapshot
            .owners()
            .contains(&("scene-depth".to_owned(), texture_bytes(&depth)))
    );
    drop(depth);
    assert_eq!(census.snapshot(), before);
}
