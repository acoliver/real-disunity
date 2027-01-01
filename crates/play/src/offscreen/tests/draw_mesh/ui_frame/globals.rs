use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, PropertyValue, RenderTextureId, RendererListDesc, TargetRef,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::ui::presentation::CanvasCamera;

use crate::offscreen::assets::Assets;
use crate::player_textures::FIRST_PLAYER_TEXTURE;

use super::super::super::assets::texture;
use super::super::super::support::{camera, renderer, set_global_in_earlier_take, texture_slot};
use super::super::{
    ARGB32, FRAGMENT, PassSpec, ResourceKind, SyntheticShader, WGSL, binding, no_cull, parameters,
    record, slot, stored_assets::Meshes, synthetic_shader, target, variant,
};
use super::{
    Atlas, BLUE, GREEN, MESH, OffscreenWork, PlayerKernels, RED, TextureRef, UiFrame, World,
    atlas_id, flush_atlas, frame_snapshot, host, material, plan, quad, set_ui_queue, stored, world,
};

mod snapshot_collision;

pub(super) const BLACK: [u8; 4] = [0, 0, 0, 255];

pub(in super::super) fn sampling_passes() -> SyntheticShader {
    let source = format!(
        "{WGSL}\n{}",
        r"
@group(0) @binding(2) var last: texture_2d<f32>;
@group(0) @binding(3) var last_sampler: sampler;
@fragment fn fs_sample(in: VOut) -> @location(0) vec4<f32> {
    return material.tint * textureSampleLevel(last, last_sampler, in.uv, 0.0);
}"
    );
    let mut params = parameters();
    params.bindings.extend([
        binding(
            "_Last",
            slot(0, 2, FRAGMENT),
            ResourceKind::Texture {
                sampler: Some(slot(0, 3, FRAGMENT)),
                dimension: 4,
            },
        ),
        binding("", slot(0, 3, FRAGMENT), ResourceKind::Sampler { state: 0 }),
    ]);
    no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(&[], &source, "fs_sample", params)],
        }],
    ))
}

pub(super) fn filled(world: &mut World, value: [f32; 4]) -> RenderTextureId {
    let id = target(world, ARGB32);
    clear(world, TargetRef::Render(id), value);
    id
}

pub(super) fn clear(world: &mut World, target: TargetRef, value: [f32; 4]) {
    record(
        world,
        OffscreenWork::SetRenderTarget {
            color: vec![target],
            depth: None,
            mip: 0,
            face: -1,
            slice: -1,
        },
    );
    record(
        world,
        OffscreenWork::ClearRenderTarget {
            color: true,
            depth: false,
            stencil: false,
            value,
            depth_value: 1.,
            stencil_value: 0,
        },
    );
}

pub(super) fn new_camera(world: &mut World) -> ComponentHandle {
    camera(
        world,
        Camera::default(),
        glam::Vec3::ZERO,
        glam::Quat::IDENTITY,
    )
}

pub(super) const RESET: TextureRef = TextureRef::Asset(FIRST_PLAYER_TEXTURE);

pub(super) fn start_with_asset(world: &mut World) {
    set_global_in_earlier_take(
        world,
        PropertyValue::Texture("_Last".into(), texture_slot(RESET)),
    );
}

pub(super) fn write_last(world: &mut World, texture: TextureRef) {
    // Preserve every command, even when no draw separates the writes.
    record(
        world,
        OffscreenWork::SetGlobal(PropertyValue::Texture(
            "_Last".into(),
            texture_slot(texture),
        )),
    );
}

pub(super) fn draw_list(world: &mut World, camera: ComponentHandle, id: u64) {
    draw_list_in_queue(world, camera, id, 2501, 5000);
}

fn draw_list_in_queue(
    world: &mut World,
    camera: ComponentHandle,
    id: u64,
    queue_min: i32,
    queue_max: i32,
) {
    record(
        world,
        OffscreenWork::Cull {
            id,
            camera,
            culling_mask: u32::MAX,
            planes: Vec::new(),
            options: 0,
        },
    );
    let list = world
        .create_renderer_list(RendererListDesc::Draw {
            cull: id,
            pass_tags: vec!["Alpha".into()],
            queue_min,
            queue_max,
            layer_mask: u32::MAX,
            rendering_layer_mask: u32::MAX,
            sorting: 0,
            per_object: 0,
            override_material: None,
            override_pass: 0,
        })
        .unwrap();
    record(world, OffscreenWork::DrawRendererList { list });
}

pub(super) fn sampling_frame(
    world: &mut World,
    cameras: &[Option<ComponentHandle>],
    asset_color: [u8; 4],
) -> (UiFrame, GraphicsSnapshot, Meshes) {
    let sample = super::super::material(world, "ui_global", [1.; 4], [0.; 4]);
    set_ui_queue(world, sample);
    let sampler = Some(material(world, sample));
    let draws = cameras.iter().zip(0_u16..).map(|(&camera, index)| {
        let mut draw = quad(sampler, None, [2. * f32::from(index), 0., 2., 2.]);
        draw.canvas_camera = camera.map(|camera| CanvasCamera {
            camera,
            layer: 0,
            world_per_pixel: 1.,
        });
        draw
    });
    let (plan, layers) = plan(draws.collect());
    let mut assets = stored([]);
    assets.textures.insert(
        FIRST_PLAYER_TEXTURE,
        texture(4, true, asset_color.repeat(2)),
    );
    let (frame, snapshot, _) = frame_snapshot(world, &plan, &layers);
    (frame, snapshot, assets)
}

pub(super) fn sample_atlas(
    world: &mut World,
    cameras: &[Option<ComponentHandle>],
    asset_color: [u8; 4],
) -> Atlas {
    let (frame, snapshot, assets) = sampling_frame(world, cameras, asset_color);
    let atlas = flush_atlas(&frame, snapshot, &assets);
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.examples
    );
    atlas
}

#[test]
fn camera_canvases_sample_the_frame_grab_before_reset() {
    let mut world = world();
    start_with_asset(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let source = new_camera(&mut world);
    let canvas = new_camera(&mut world);
    let other = new_camera(&mut world);
    draw_list(&mut world, source, 1);
    write_last(&mut world, TextureRef::Render(red));
    draw_list(&mut world, canvas, 2);
    draw_list(&mut world, other, 3);
    write_last(&mut world, RESET);

    let atlas = sample_atlas(&mut world, &[Some(canvas), None, Some(other)], BLACK);
    assert!(
        atlas.is([2, 0, 2, 2], BLACK),
        "overlay samples the reset asset"
    );
    assert_eq!(
        atlas.at(0, 0),
        RED,
        "the grab precedes the canvas camera's cull"
    );
    assert!(atlas.is([0, 0, 2, 2], RED));
    assert!(
        atlas.is([4, 0, 2, 2], RED),
        "both camera canvases sample the grab"
    );
}

#[test]
fn camera_canvas_samples_the_unrestored_frame_global() {
    let mut world = world();
    start_with_asset(&mut world);
    let blue = filled(&mut world, [0., 0., 1., 1.]);
    let camera = new_camera(&mut world);
    write_last(&mut world, TextureRef::Render(blue));
    draw_list(&mut world, camera, 1);

    let atlas = sample_atlas(&mut world, &[Some(camera), None], BLACK);
    assert!(atlas.is([0, 0, 2, 2], BLUE), "camera canvas samples blue");
    assert!(atlas.is([2, 0, 2, 2], BLUE), "overlay samples blue");
}

#[test]
fn camera_canvas_uses_the_later_all_queue_list_over_a_transparent_only_list() {
    let mut world = world();
    start_with_asset(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let blue = filled(&mut world, [0., 0., 1., 1.]);
    let camera = new_camera(&mut world);
    write_last(&mut world, TextureRef::Render(red));
    draw_list(&mut world, camera, 1);
    write_last(&mut world, TextureRef::Render(blue));
    draw_list_in_queue(&mut world, camera, 2, 0, 5000);
    write_last(&mut world, RESET);

    let atlas = sample_atlas(&mut world, &[Some(camera)], BLACK);
    assert_eq!(atlas.at(0, 0), BLUE, "the later qualifying list wins");
}

#[test]
fn camera_canvas_uses_the_last_of_two_synchronous_prefixes_once() {
    use crate::offscreen::{UiBatch, UiProgress};

    let mut world = world();
    start_with_asset(&mut world);
    let camera = new_camera(&mut world);
    let first_texture = filled(&mut world, [1., 0., 0., 1.]);
    write_last(&mut world, TextureRef::Render(first_texture));
    draw_list(&mut world, camera, 1);
    let (frame, first, assets) = sampling_frame(&mut world, &[Some(camera)], BLACK);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let mut progress = UiProgress::default();
    let assets = frame.assets(&assets);
    let first = flush_canvas_batch(
        &mut host,
        &first,
        &frame,
        UiBatch::Prefix(&mut progress),
        &assets,
    )
    .expect("first synchronous prefix");

    let blue = filled(&mut world, [0., 0., 1., 1.]);
    write_last(&mut world, TextureRef::Render(blue));
    draw_list(&mut world, camera, 2);
    write_last(&mut world, RESET);
    let second = canvas_snapshot(&mut world, &frame);
    let second = flush_canvas_batch(
        &mut host,
        &second,
        &frame,
        UiBatch::Prefix(&mut progress),
        &assets,
    )
    .expect("the later matching synchronous prefix must win");

    let final_snapshot = canvas_snapshot(&mut world, &frame);
    let final_batch = flush_canvas_batch(
        &mut host,
        &final_snapshot,
        &frame,
        UiBatch::Final(&progress),
        &assets,
    )
    .expect("frame with two prefixes");
    assert_prefixes_did_not_draw([first, second]);
    assert_final_canvas(&mut host, &frame, final_snapshot, &assets, &final_batch);
}

pub(super) fn canvas_snapshot(world: &mut World, frame: &UiFrame) -> GraphicsSnapshot {
    let mut snapshot = super::snapshot(world);
    snapshot.include_materials(world, frame.runs.iter().map(|run| run.material));
    snapshot
}

pub(super) fn flush_canvas_batch(
    host: &mut crate::offscreen::OffscreenHost,
    snapshot: &GraphicsSnapshot,
    frame: &UiFrame,
    batch: crate::offscreen::UiBatch<'_>,
    assets: &dyn Assets,
) -> Result<super::FlushOutcome, crate::offscreen::FlushError> {
    host.flush_work(
        crate::offscreen::FrameWork {
            snapshot,
            ui: Some(frame),
            batch,
        },
        assets,
    )
}

fn assert_prefixes_did_not_draw(outcomes: [super::FlushOutcome; 2]) {
    for outcome in outcomes {
        assert!(
            !outcome.report.built_by_kind.contains_key("DrawMesh"),
            "a synchronous prefix must not commit a tentative canvas draw"
        );
    }
}

fn assert_final_canvas(
    host: &mut crate::offscreen::OffscreenHost,
    frame: &UiFrame,
    mut snapshot: GraphicsSnapshot,
    assets: &dyn Assets,
    final_batch: &super::FlushOutcome,
) {
    assert_eq!(final_batch.report.built_by_kind["DrawMesh"], 1);
    assert!(
        final_batch.report.failures.is_empty(),
        "{:?}",
        final_batch.report.examples
    );
    let [width, height] = frame.atlas_size();
    snapshot.work.make_mut().push(OffscreenWork::ReadPixels {
        request: 1,
        texture: atlas_id(),
        x: 0,
        y: 0,
        width,
        height,
    });
    let atlas_readback = flush_canvas_batch(
        host,
        &snapshot,
        frame,
        crate::offscreen::UiBatch::Prefix(&mut crate::offscreen::UiProgress::default()),
        assets,
    )
    .unwrap();
    assert_eq!(atlas_readback.pixels.len(), 1);
    let rgba = &atlas_readback.pixels[0].rgba[..4];
    assert_eq!(
        std::array::from_fn(|channel| super::byte(rgba[channel])),
        BLUE
    );
}

pub(super) fn allocate_grab(world: &mut World, name_id: i32) {
    use worldrunner_world_simulation::graphics::{WorldRenderTexture, WorldSampler};

    record(
        world,
        OffscreenWork::AllocateTemporary {
            name_id,
            desc: WorldRenderTexture {
                width: 4,
                height: 4,
                format: 8,
                depth_bits: 0,
                depth_stencil_format: 0,
                mip_count: 1,
                srgb: false,
                dimension: 2,
                volume_depth: 1,
                auto_generate_mips: false,
                sampler: WorldSampler::default(),
                generation: 0,
            },
        },
    );
}

fn flush_prefixes(
    host: &mut crate::offscreen::OffscreenHost,
    snapshots: [&GraphicsSnapshot; 2],
    assets: &dyn Assets,
) -> crate::offscreen::UiProgress {
    let mut progress = crate::offscreen::UiProgress::default();
    for snapshot in snapshots {
        let flushed = host
            .flush_work(
                crate::offscreen::FrameWork {
                    snapshot,
                    ui: None,
                    batch: crate::offscreen::UiBatch::Prefix(&mut progress),
                },
                assets,
            )
            .unwrap();
        assert!(
            flushed.report.failures.is_empty(),
            "{:?}",
            flushed.report.examples
        );
        assert!(!flushed.report.built_by_kind.contains_key("DrawMesh"));
    }
    progress
}

#[test]
fn camera_canvas_keeps_the_list_texture_through_overwrite_release_and_reuse() {
    use crate::offscreen::{FrameWork, UiBatch};

    let mut world = world();
    start_with_asset(&mut world);
    let camera = new_camera(&mut world);
    let name_id = 42;
    let grab = TargetRef::Temporary(name_id);
    allocate_grab(&mut world, name_id);
    clear(&mut world, grab, [1., 0., 0., 1.]);
    write_last(&mut world, TextureRef::Temporary(name_id));
    draw_list(&mut world, camera, 1);
    clear(&mut world, grab, [0., 1., 0., 1.]);
    record(&mut world, OffscreenWork::ReleaseTemporary { name_id });
    let prefix = super::snapshot(&mut world);

    allocate_grab(&mut world, name_id);
    clear(&mut world, grab, [0., 0., 1., 1.]);
    write_last(&mut world, TextureRef::Temporary(name_id));
    let reuse = super::snapshot(&mut world);

    write_last(&mut world, RESET);
    let (frame, mut suffix, assets) = sampling_frame(&mut world, &[Some(camera), None], BLACK);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let progress = flush_prefixes(&mut host, [&prefix, &reuse], &assets);
    let finished = host
        .flush_work(
            FrameWork {
                snapshot: &suffix,
                ui: Some(&frame),
                batch: UiBatch::Final(&progress),
            },
            &frame.assets(&assets),
        )
        .expect("final presentation must use the drained list");
    assert!(
        finished.report.failures.is_empty(),
        "{:?}",
        finished.report.examples
    );
    assert_eq!(finished.report.built_by_kind["DrawMesh"], 2);
    assert_readback_keeps_list_allocation(&mut host, &frame, &mut suffix, &assets);
}

fn assert_readback_keeps_list_allocation(
    host: &mut crate::offscreen::OffscreenHost,
    frame: &UiFrame,
    suffix: &mut GraphicsSnapshot,
    assets: &Meshes,
) {
    let [width, height] = frame.atlas_size();
    suffix.work.make_mut().push(OffscreenWork::ReadPixels {
        request: 1,
        texture: atlas_id(),
        x: 0,
        y: 0,
        width,
        height,
    });
    let read = flush_canvas_batch(
        host,
        suffix,
        frame,
        crate::offscreen::UiBatch::Prefix(&mut crate::offscreen::UiProgress::default()),
        &frame.assets(assets),
    )
    .unwrap();
    assert_eq!(read.pixels.len(), 1);
    let texel =
        |x: usize| std::array::from_fn(|channel| super::byte(read.pixels[0].rgba[4 * x + channel]));
    assert_eq!(texel(0), RED, "the recorded allocation was red at the list");
    assert_eq!(texel(2), BLACK, "overlay sees the current reset binding");
}

#[test]
fn camera_canvas_uses_the_final_visibility_after_a_prefix() {
    use crate::offscreen::{FrameWork, UiBatch, UiProgress};

    let mut world = world();
    start_with_asset(&mut world);
    let camera = new_camera(&mut world);
    draw_list(&mut world, camera, 1);
    let (frame, prefix, assets) = sampling_frame(&mut world, &[Some(camera)], BLACK);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let mut progress = UiProgress::default();
    let earlier = host
        .flush_work(
            FrameWork {
                snapshot: &prefix,
                ui: Some(&frame),
                batch: UiBatch::Prefix(&mut progress),
            },
            &frame.assets(&assets),
        )
        .unwrap();

    filled(&mut world, [1., 0., 1., 1.]);
    let final_snapshot = super::snapshot(&mut world);
    let later = host
        .flush_work(
            FrameWork {
                snapshot: &final_snapshot,
                ui: None,
                batch: UiBatch::Final(&progress),
            },
            &assets,
        )
        .expect("a canvas gone from the final presentation needs no placement");
    for outcome in [earlier, later] {
        assert!(!outcome.report.built_by_kind.contains_key("DrawMesh"));
        assert!(
            outcome.report.failures.is_empty(),
            "{:?}",
            outcome.report.examples
        );
    }
}

#[test]
fn camera_canvas_samples_globals_at_empty_and_nonempty_transparent_lists() {
    for transparent_has_draw in [false, true] {
        let mut world = world();
        start_with_asset(&mut world);
        let red = filled(&mut world, [1., 0., 0., 1.]);
        let green = filled(&mut world, [0., 1., 0., 1.]);
        let camera = new_camera(&mut world);
        let opaque = super::super::material(&mut world, "camera", [0., 0., 1., 1.], [0.; 4]);
        renderer(&mut world, 0, MESH, vec![Some(opaque)]);
        if transparent_has_draw {
            let transparent =
                super::super::material(&mut world, "camera", [0., 0., 1., 1.], [0.; 4]);
            set_ui_queue(&mut world, transparent);
            renderer(&mut world, 0, MESH, vec![Some(transparent)]);
        }
        let camera_target = target(&mut world, ARGB32);
        record(
            &mut world,
            OffscreenWork::CameraRender {
                camera,
                target: camera_target,
            },
        );
        draw_list_in_queue(&mut world, camera, 1, 0, 2500);
        write_last(&mut world, TextureRef::Render(red));
        draw_list(&mut world, camera, 2);
        write_last(&mut world, TextureRef::Render(green));

        let (frame, snapshot, mut assets) = sampling_frame(&mut world, &[Some(camera)], BLACK);
        assets.meshes.insert(MESH, super::super::left_half());
        let atlas = flush_atlas(&frame, snapshot, &assets);

        assert!(
            atlas.outcome.report.failures.is_empty(),
            "{:?}",
            atlas.outcome.report
        );
        assert_eq!(
            atlas.outcome.report.lists.empty,
            usize::from(!transparent_has_draw)
        );
        assert_eq!(
            atlas.outcome.report.lists.drawn,
            1 + usize::from(transparent_has_draw)
        );
        assert!(
            atlas.is([0, 0, 2, 2], RED),
            "camera canvas uses the texture set before its transparent list; list has draw: {transparent_has_draw}"
        );
    }
}

#[test]
fn camera_canvas_keeps_an_unchanged_frame_start_global() {
    let mut world = world();
    start_with_asset(&mut world);
    let camera = new_camera(&mut world);
    draw_list(&mut world, camera, 1);

    let atlas = sample_atlas(&mut world, &[Some(camera)], BLUE);
    assert!(atlas.is([0, 0, 2, 2], BLUE));
}

fn reset_after_two_writes(world: &mut World) -> ComponentHandle {
    start_with_asset(world);
    let red = filled(world, [1., 0., 0., 1.]);
    let green = filled(world, [0., 1., 0., 1.]);
    let camera = new_camera(world);
    write_last(world, TextureRef::Render(red));
    write_last(world, TextureRef::Render(green));
    draw_list(world, camera, 1);
    write_last(world, RESET);
    camera
}

#[test]
fn camera_canvas_samples_the_latest_write_at_its_list_before_a_reset() {
    let mut world = world();
    let camera = reset_after_two_writes(&mut world);
    let atlas = sample_atlas(&mut world, &[Some(camera), None], BLACK);
    assert_eq!(
        atlas.at(0, 0),
        GREEN,
        "green was the last value before the reset"
    );
    assert!(atlas.is([0, 0, 2, 2], GREEN));
    assert!(atlas.is([2, 0, 2, 2], BLACK));
}

#[test]
fn authored_atlas_scopes_the_list_draw_value_to_the_camera_canvas() {
    let mut world = world();
    let camera = reset_after_two_writes(&mut world);
    let (frame, snapshot, assets) = sampling_frame(&mut world, &[Some(camera), None], BLACK);
    let (width, texels) = authored_atlas(&frame, &snapshot, &assets);
    for row in 0..2 {
        let start = row * width as usize;
        assert_eq!(&texels[start..start + 4], &[GREEN, GREEN, BLACK, BLACK]);
    }
}

#[test]
fn camera_canvas_uses_the_atlas_value_when_the_frame_started_unset() {
    let mut world = world();
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let camera = new_camera(&mut world);
    let other = new_camera(&mut world);
    write_last(&mut world, TextureRef::Render(red));
    draw_list(&mut world, other, 2);
    write_last(&mut world, RESET);
    draw_list(&mut world, camera, 1);

    let atlas = sample_atlas(&mut world, &[Some(camera), None], BLACK);
    assert_eq!(
        atlas.at(0, 0),
        BLACK,
        "black differs from the unset frame start"
    );
    assert!(atlas.is([0, 0, 4, 2], BLACK));
}

#[test]
fn camera_canvases_and_overlay_sample_the_atlas_value() {
    let mut world = world();
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let black = filled(&mut world, [0., 0., 0., 1.]);
    let blue = filled(&mut world, [0., 0., 1., 1.]);
    filled(&mut world, [0.; 4]);
    super::identity_view(&mut world);
    let canvas_camera = new_camera(&mut world);
    let other_camera = new_camera(&mut world);
    write_last(&mut world, TextureRef::Render(black));
    write_last(&mut world, TextureRef::Render(red));
    let paint = super::flat(&mut world, [1.; 4]);
    super::draw_mesh(&mut world, MESH, super::Mat4::IDENTITY, paint, 0, -1);
    write_last(&mut world, TextureRef::Render(blue));
    draw_list(&mut world, canvas_camera, 1);
    draw_list(&mut world, other_camera, 2);

    let (frame, snapshot, mut meshes) = sampling_frame(
        &mut world,
        &[Some(canvas_camera), None, Some(other_camera)],
        BLACK,
    );
    meshes.meshes.insert(MESH, super::left_half());
    let atlas = flush_atlas(&frame, snapshot.clone(), &meshes);
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.examples
    );
    assert_canvas_globals(atlas.width, &atlas.texels);
    let (width, texels) = authored_atlas(&frame, &snapshot, &meshes);
    assert_canvas_globals(width, &texels);
}

fn assert_canvas_globals(width: u32, texels: &[[u8; 4]]) {
    let at = |column, row| texels[(row * width + column) as usize];
    let is = |[x, y, w, h]: [u32; 4], expected| {
        (y..y + h).all(|row| (x..x + w).all(|column| at(column, row) == expected))
    };
    assert!(
        is([2, 0, 2, 2], BLUE),
        "overlay draw uses frame-end globals"
    );
    assert!(
        is([4, 0, 2, 2], BLUE),
        "second rendered camera uses the global at its renderer list"
    );
    assert_eq!(
        at(0, 0),
        BLUE,
        "camera canvas uses the global at its renderer list"
    );
    assert!(is([0, 0, 2, 2], BLUE));
}

fn authored_atlas(
    frame: &UiFrame,
    snapshot: &GraphicsSnapshot,
    assets: &dyn Assets,
) -> (u32, Vec<[u8; 4]>) {
    use crate::offscreen::{FrameWork, Settling, ids};
    use worldrunner_render_scene::compositor::FrameRenderer;
    use worldrunner_scene_viewer::entry_observation::{FrameEntries, FramePlan};

    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let work = FrameWork {
        snapshot,
        ui: Some(frame),
        batch: crate::offscreen::UiBatch::Whole,
    };
    let frame_build = host
        .frame(work, &frame.assets(assets), Settling::Wait, &[])
        .unwrap();
    assert!(
        frame_build.report.failures.is_empty(),
        "{:?}",
        frame_build.report.examples
    );
    let mut operations = frame_build.built.unwrap().operations;
    let read = operations
        .read_back(ids::render_texture(atlas_id()), 0, 0)
        .unwrap();
    let runtime = host.runtime_mut();
    let device = runtime.device();
    let mut encoder = runtime.authority().begin(device).unwrap();
    let admitted = operations.admit(&encoder).unwrap();
    let entries: Vec<_> = admitted.entries().collect();
    let plan = FramePlan {
        entries: FrameEntries::Mixed {
            entries: &entries,
            imports: admitted.imports(),
        },
        views: &[],
        requested: &[],
    };
    FrameRenderer::new(device)
        .encode_frozen(device, &mut encoder, &plan, &mut [])
        .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    assert_eq!(read.format(), wgpu::TextureFormat::Rgba8UnormSrgb);
    let [width, _] = read.size();
    let texels = read
        .bytes(device)
        .chunks_exact(4)
        .map(|texel| texel.try_into().unwrap())
        .collect();
    (width, texels)
}
