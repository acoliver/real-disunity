//! The engine G-buffer pass of a deferred route draws the game-declared meshes with the game's
//! G-buffer entry into the route's targets, and a scene without a route plans no such pass.
use super::declared_casters::{declared_scene, declared_scene_with_scale, programs};
use super::fixture::{settings, view};
use super::*;
use crate::draw::DeferredRoute;

/// The 0.25, 0.5, 0.75 albedo the test program's G-buffer entry writes, in `Rgba8Unorm`.
pub(super) const ALBEDO: [u8; 4] = [64, 128, 191, 255];

pub(super) fn read_rgba8(context: &GpuContext, texture: &wgpu::Texture) -> Vec<[u8; 4]> {
    let [width, height] = [texture.width(), texture.height()];
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = context.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("G-buffer readback"),
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = context.submission().begin(context.device()).unwrap();
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    // The lane submits on its own thread; the buffer is mapped only once the copy is submitted.
    encoder.finish().submit().unwrap().index().unwrap();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |result| result.unwrap());
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let bytes = buffer.slice(..).get_mapped_range().unwrap();
    (0..height)
        .flat_map(|y| {
            let start = (y * row) as usize;
            bytes[start..start + (width * 4) as usize]
                .chunks_exact(4)
                .map(|texel| [texel[0], texel[1], texel[2], texel[3]])
                .collect::<Vec<_>>()
        })
        .collect()
}

pub(super) fn route() -> DeferredRoute {
    DeferredRoute::new(vec![("albedo", wgpu::TextureFormat::Rgba8Unorm)])
}

fn frame(renderer: &mut ShadowedScene, context: &GpuContext) {
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(renderer, &mut scheduler, context, &view(), &target).unwrap();
}

#[test]
fn declared_meshes_draw_into_the_engine_gbuffer_with_the_game_entry() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    let gpu = renderer.scene_mut();
    gpu.set_game_material_programs(&programs(0)).unwrap();
    gpu.set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let albedo = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .expect("the route's albedo target");
    assert_eq!(
        [albedo.width(), albedo.height()],
        [view().viewport().width, view().viewport().height]
    );
    let texels = read_rgba8(&context, &albedo);
    let drawn = texels.iter().filter(|&&texel| texel == ALBEDO).count();
    assert!(drawn > 16, "the declared quad covers {drawn} texels");
    // The engine-format ground plane draws nothing into the G-buffer.
    assert_eq!(texels[0], [0; 4]);
    assert_eq!(
        drawn + texels.iter().filter(|&&t| t == [0; 4]).count(),
        texels.len()
    );
}

#[test]
fn gbuffer_unpack_restores_the_stored_position_scale() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let capture = |scene| {
        let mut renderer = shadowed(&context, &scene, settings()).unwrap();
        renderer
            .scene_mut()
            .set_game_material_programs(&programs(0))
            .unwrap();
        renderer.scene_mut().set_deferred_route(Some(route()));
        frame(&mut renderer, &context);
        let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
        read_rgba8(&context, &albedo)
    };
    let plain = capture(declared_scene());
    let packed = capture(declared_scene_with_scale(4.0));
    assert_eq!(packed, plain, "unpack restores the same G-buffer texels");
}

#[test]
fn a_scene_without_a_route_has_no_gbuffer() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    frame(&mut renderer, &context);
    assert!(renderer.scene_mut().gbuffer_texture(0).is_none());
}

/// The G-buffer entry reads the placement's own game record: the declared quad is object 1, so
/// changing record 1 changes its texels, and changing record 0 (the ground's) does not.
#[test]
fn a_declared_placement_reads_its_own_game_record() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let capture = |records: [[f32; 4]; 3]| {
        let mut program = super::declared_casters::game_program(0);
        program.instance_data = records
            .into_iter()
            .flatten()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
            .into();
        let mut programs = crate::object::GameMaterialPrograms::default();
        programs.register(program);
        let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
        renderer
            .scene_mut()
            .set_game_material_programs(&programs)
            .unwrap();
        renderer.scene_mut().set_deferred_route(Some(route()));
        frame(&mut renderer, &context);
        let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
        read_rgba8(&context, &albedo)
    };
    let quad = [1.0, 0.0, 0.0, 1.0];
    let red = capture([[0.0; 4], quad, [0.0; 4]]);
    assert!(red.iter().filter(|&&t| t == [255, 0, 0, 255]).count() > 16);
    let ground_changed = capture([[0.0, 1.0, 0.0, 1.0], quad, [0.0; 4]]);
    assert_eq!(ground_changed, red, "record 0 belongs to the ground");
}

#[test]
fn deferred_gbuffer_targets_refuse_when_the_census_has_no_room() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let census = context.submission().census().clone();
    let resident_targets = census
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget);
    let held = u64::try_from(census.snapshot().total()).unwrap();
    let viewport = view().viewport();
    let albedo_bytes = u64::from(viewport.width) * u64::from(viewport.height) * 4;
    census.set_capacity(held + albedo_bytes + 1);

    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let error = render_target(&mut renderer, &mut scheduler, &context, &view(), &target)
        .expect_err("the deferred targets exceed the remaining census capacity");

    let message = error.to_string();
    assert!(message.contains("deferred G-buffer depth"), "{message}");
    assert_eq!(
        census
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget),
        resident_targets,
        "a refused route leaves no G-buffer target resident"
    );
}
