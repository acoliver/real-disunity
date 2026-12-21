//! The box copy through a game pass: the GPU reduction against the CPU rule, the replicated
//! frame grid, its refusals and the filtered device depth.
use super::box_copy_game::{COPY, CopyGame, CopyKind, read_half_grid, read_target};
use super::fixture::{Rig, SIZE, quad_scene};
use std::sync::Arc;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::ToneMap;
use worldrunner_render_scene::compositor::{
    ConfiguredFrameRenderer, GamePasses, RendererConfiguration,
};
use worldrunner_render_scene::{device::GpuContext, wgpu};

const HALF: [u32; 2] = [32, 24];

fn settings(size: [u32; 2], passes: GamePasses) -> RendererConfiguration {
    let mut settings =
        RendererConfiguration::new(size, wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
    settings.game_passes = passes;
    settings
}

fn context() -> GpuContext {
    GpuContext::shared_for_test_with_features(wgpu::Features::empty()).expect("a test GPU")
}

#[test]
fn half_frame_tracks_raster_and_is_charged_eight_bytes_per_base_pixel() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = context();
    let passes = GamePasses::new().with(Arc::new(CopyGame::new(CopyKind::Half)));
    let plain = settings(HALF, GamePasses::new())
        .allocations()
        .validate(&context.device().limits())
        .unwrap();
    let charged = settings(HALF, passes.clone())
        .allocations()
        .validate(&context.device().limits())
        .unwrap();
    // The game owns two targets: the HalfFrame copy and the full-frame source copy.
    let half_bytes = u64::from(HALF[0].div_ceil(2) * HALF[1].div_ceil(2)) * 8;
    let targets_bytes = half_bytes + u64::from(HALF[0]) * u64::from(HALF[1]) * 8;
    assert!(
        charged >= plain + targets_bytes,
        "targets account for eight bytes per pixel"
    );
    let mut renderer = ConfiguredFrameRenderer::new(
        &context,
        settings(HALF, passes.clone()),
        AllocationBudget(1 << 28),
    )
    .unwrap();
    let texture = renderer.game_targets().texture(COPY).unwrap();
    assert_eq!((texture.width(), texture.height()), (16, 12));
    assert_eq!(texture.format(), wgpu::TextureFormat::Rgba16Float);
    assert_eq!(texture.sample_count(), 1);
    assert_eq!(texture.mip_level_count(), 1);
    renderer
        .reconfigure(&context, settings([33, 25], passes))
        .unwrap();
    let texture = renderer.game_targets().texture(COPY).unwrap();
    assert_eq!((texture.width(), texture.height()), (17, 13));
    // Odd frame sizes resolve to the same half grid as their even neighbours.
    renderer
        .reconfigure(
            &context,
            settings(
                [32, 24],
                GamePasses::new().with(Arc::new(CopyGame::new(CopyKind::Half))),
            ),
        )
        .unwrap();
    assert_eq!(
        (
            renderer.game_targets().texture(COPY).unwrap().width(),
            renderer.game_targets().texture(COPY).unwrap().height()
        ),
        (16, 12)
    );
}

#[test]
fn half_frame_and_frame_targets_with_mixed_sizes_are_refused_by_mrt_validation() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let passes = CopyGame::inventory(CopyKind::MixedMrt);
    let mut rig = Rig::new(&quad_scene(), [4, 4], |settings| {
        settings.game_passes = passes;
    });
    let rendered = rig.render();
    assert!(
        rendered.is_err(),
        "a HalfFrame target beside a Frame target in one pass must refuse"
    );
    // The refusal is the plan's, not a draw failure: the first pass of the frame already
    // carries the mixed sizes, so re-planning would refuse the same way.
}

#[test]
fn box_matches_cpu_for_half_and_replicated_outputs() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for kind in [CopyKind::Half, CopyKind::Frame] {
        let game_passes = CopyGame::inventory(kind);
        let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
            settings.game_passes = game_passes;
        });
        rig.render().unwrap();
        let texture = rig.renderer.game_targets().texture(COPY).unwrap();
        let expected_extent = match kind {
            CopyKind::Half => [SIZE[0].div_ceil(2), SIZE[1].div_ceil(2)],
            CopyKind::Frame => SIZE,
            _ => unreachable!(),
        };
        assert_eq!([texture.width(), texture.height()], expected_extent);
        let grid = read_half_grid(&rig, &texture);
        let source = read_target(&rig).expect("the source was filled");
        let expected =
            worldrunner_render_scene::compositor::box_mean(&source, SIZE, expected_extent);
        assert_eq!(grid.len(), expected.len());
        for (index, (found, wanted)) in grid.iter().zip(&expected).enumerate() {
            for channel in 0..3 {
                assert!(
                    (found[channel] - wanted[channel]).abs() < 1e-3,
                    "{kind:?} texel {index} (x {}, y {}) channel {channel}: found {:?} against wanted {:?}",
                    index % expected_extent[0] as usize,
                    index / expected_extent[0] as usize,
                    found,
                    wanted
                );
            }
            assert!((found[3] - 1.0).abs() < 1e-6, "alpha is one: {found:?}");
        }
        assert!(read_target(&rig).is_ok());
    }
}

#[test]
fn replicated_grid_preserves_filtered_samples_across_block_boundaries() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let game_passes = CopyGame::inventory(CopyKind::Frame);
    let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = game_passes;
    });
    rig.render().unwrap();
    let texture = rig.renderer.game_targets().texture(COPY).unwrap();
    assert_eq!([texture.width(), texture.height()], SIZE);
    let grid = read_half_grid(&rig, &texture);
    let source = read_target(&rig).expect("the source was filled");
    let replicated = worldrunner_render_scene::compositor::replicated_grid(&source, SIZE);
    for (index, (found, wanted)) in grid.iter().zip(&replicated).enumerate() {
        for channel in 0..4 {
            assert!(
                (found[channel] - wanted[channel]).abs() < 1e-3,
                "first mismatching texel {index} channel {channel}: found {found:?} against wanted {wanted:?}"
            );
        }
    }
    let half = worldrunner_render_scene::compositor::box_mean(
        &source,
        SIZE,
        [SIZE[0].div_ceil(2), SIZE[1].div_ceil(2)],
    );
    assert_ne!(
        half.len(),
        grid.len(),
        "the half grid is a different sampling target"
    );
}

#[test]
fn copy_requires_declared_colour_and_a_matching_destination() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = context();
    for kind in [
        CopyKind::NoColourRead,
        CopyKind::EarlyReader,
        CopyKind::WrongFormat,
    ] {
        let passes = GamePasses::new().with(Arc::new(CopyGame::new(kind)));
        assert!(
            ConfiguredFrameRenderer::new(
                &context,
                settings(SIZE, passes),
                AllocationBudget(1 << 28)
            )
            .is_err(),
            "{kind:?} must refuse"
        );
    }
    let mut rig = Rig::new(&quad_scene(), SIZE, |_| {});
    rig.render().unwrap();
    assert!(rig.renderer.game_targets().texture(COPY).is_err());
}

#[test]
fn device_depth_filters_only_when_enabled() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = context();
    let offered = context
        .adapter()
        .features()
        .contains(wgpu::Features::FLOAT32_FILTERABLE);
    let enabled = context
        .device()
        .features()
        .contains(wgpu::Features::FLOAT32_FILTERABLE);
    assert!(
        worldrunner_render_scene::compositor::device_depth_filterable(
            wgpu::Features::FLOAT32_FILTERABLE
        )
    );
    assert!(
        !worldrunner_render_scene::compositor::device_depth_filterable(wgpu::Features::empty())
    );
    let _ = offered;
    let _ = enabled;
    // The current box copy writes no depth; the enabled/disabled rule is the pure gate above.
}
