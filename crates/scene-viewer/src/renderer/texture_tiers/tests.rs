use super::*;
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass};
use worldrunner_render_plan::{SceneTexture, TexelFormat, TextureColorSpace, TextureHandle};

pub(in crate::renderer) fn prepared(reducible: &[u32]) -> PreparedScene {
    let base = super::super::retained_tests::source();
    let bytes = (0..7).map(|level| 4 * (64_usize >> level).pow(2)).sum();
    let texture = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 64,
        height: 64,
        mips: 7,
        bytes: vec![128; bytes].into(),
    };
    let scene = base
        .with_resources(
            worldrunner_render_plan::SceneResources::new(
                vec![texture.clone(), texture],
                base.resources().materials().to_vec(),
            )
            .unwrap(),
            base.geometry().clone(),
            base.effects().cloned(),
        )
        .unwrap()
        .with_reducible_textures(
            reducible
                .iter()
                .copied()
                .map(TextureHandle::from_raw)
                .collect(),
        )
        .unwrap();
    PreparedScene::new(&scene).unwrap()
}

pub(in crate::renderer) fn tiers() -> TextureTiers {
    TextureTiers {
        policy: Some(TextureTierPolicy {
            budget_fraction_micro: 1_000_000,
            max_dropped_levels: 2,
        }),
        chosen: None,
        memory_override: None,
    }
}

#[test]
fn new_fixed_textures_consume_the_budget_before_reducible_textures() {
    let choice = tiers()
        .prepare(&mut prepared(&[0]), Some(30_000), 0, 0)
        .unwrap();
    assert_eq!(choice.dropped_levels, 1);
    assert_eq!(choice.authored_bytes, 21_844);
    assert_eq!(choice.kept_bytes, 5_460);
    assert_eq!(choice.saved_bytes(), 16_384);
    assert!(choice.fits);
}

#[test]
fn storage_the_scene_allocates_besides_textures_deepens_the_tier() {
    let choice = tiers()
        .prepare(&mut prepared(&[0]), Some(30_000), 0, 3_000)
        .unwrap();
    assert_eq!(choice.dropped_levels, 2);
    assert_eq!((choice.budget_bytes, choice.other_bytes), (30_000, 24_844));
    assert!(choice.fits);
}

#[test]
fn a_replacement_generation_and_shadow_maps_are_planned_before_upload() {
    let limits = wgpu::Limits::default();
    let source = prepared(&[0]);
    let base = planned_bytes(&source, &limits, None, 0);
    assert_eq!(planned_bytes(&source, &limits, None, 1_000), base + 1_000);
    let shadows = super::super::retained_tests::shadow_settings();
    let depth = shadows.depth_map_bytes(source.scene().effects());
    assert!(depth >= u64::from(shadows.resolution).pow(2) * 4);
    assert_eq!(
        planned_bytes(&source, &limits, Some(shadows), 1_000),
        base + 1_000 + depth
    );
}

#[test]
fn each_material_uniform_is_planned_before_the_tier_is_chosen() {
    let limits = wgpu::Limits::default();
    let source = prepared(&[0]);
    let scene = source.scene();
    let mut materials = scene.resources().materials().to_vec();
    materials.push(materials[0]);
    let resources = worldrunner_render_plan::SceneResources::new(
        scene.resources().textures().to_vec(),
        materials,
    )
    .unwrap();
    let more = scene
        .with_resources(
            resources,
            scene.geometry().clone(),
            scene.effects().cloned(),
        )
        .unwrap();
    let more = PreparedScene::new(&more).unwrap();
    assert_eq!(
        planned_bytes(&more, &limits, None, 0) - planned_bytes(&source, &limits, None, 0),
        u64::try_from(worldrunner_render_scene::pipeline::MATERIAL_UNIFORM_BYTES).unwrap()
    );
}

const GIB: u64 = 1 << 30;

/// A 5 GiB device whose census already holds bytes, beside a scene whose fixed and reducible
/// textures do not fit at tier 0, drops to the deeper tier that fits.
#[test]
fn a_five_gib_device_drops_to_a_deeper_tier_for_fixed_and_reducible_textures() {
    let census = MemoryCensus::new();
    census.set_capacity(5 * GIB);
    let mut source = prepared(&[0]);
    let planned = planned_bytes(&source, &wgpu::Limits::default(), None, 0);
    let fixed = source.texture_bytes_where(|handle| handle != TextureHandle::from_raw(0));
    // Held leaves room for the tier 2 kept bytes but not for tier 1's.
    let held = 5 * GIB - planned - fixed - 3_000;
    let _held = census.track_owned(ResourceClass::Mesh, "held", held);
    let choice = tiers()
        .apply_to_census(&mut source, &census, planned)
        .unwrap();
    assert_eq!(choice.dropped_levels, 2);
    assert_eq!(choice.authored_bytes, 21_844);
    assert_eq!(choice.kept_bytes, 1_364);
    assert!(choice.fits);
}

/// A reservation held in the census lowers the tier chosen for the same scene, so the choice
/// counts reserved bytes as well as live ones.
#[test]
fn a_reservation_lowers_the_chosen_tier() {
    let census = MemoryCensus::new();
    census.set_capacity(5 * GIB);
    let mut source = prepared(&[0]);
    let planned = planned_bytes(&source, &wgpu::Limits::default(), None, 0);
    let fixed = source.texture_bytes_where(|handle| handle != TextureHandle::from_raw(0));
    // Held leaves room for tier 1's kept bytes but not for the authored chain.
    let held = 5 * GIB - planned - fixed - 20_000;
    let _held = census.track_owned(ResourceClass::Mesh, "held", held);
    let first = tiers()
        .apply_to_census(&mut source, &census, planned)
        .unwrap();
    assert_eq!(first.dropped_levels, 1);
    assert!(first.fits);
    let _reservation = census
        .reserve(ResourceClass::ShadowMap, "test reservation", 15_000)
        .unwrap();
    let second = tiers()
        .apply_to_census(&mut prepared(&[0]), &census, planned)
        .unwrap();
    assert_eq!(second.dropped_levels, 2);
    assert!(second.fits);
}

#[test]
fn unknown_capacity_keeps_the_authored_chain_and_counts_live_reserved_and_planned_bytes() {
    let census = MemoryCensus::new();
    let _live = census.track_owned(ResourceClass::Mesh, "live", 1_000);
    let reservation = census
        .reserve(ResourceClass::ShadowMap, "reserved", 2_000)
        .unwrap();
    let mut source = prepared(&[0]);
    let planned = planned_bytes(&source, &wgpu::Limits::default(), None, 3_000);
    let fixed = source.texture_bytes_where(|handle| handle != TextureHandle::from_raw(0));

    let choice = tiers()
        .apply_to_census(&mut source, &census, planned)
        .unwrap();

    assert_eq!(choice.dropped_levels, 0);
    assert_eq!(choice.kept_bytes, choice.authored_bytes);
    assert_eq!(choice.other_bytes, 1_000 + 2_000 + fixed + planned);
    drop(reservation);
    let released = tiers()
        .apply_to_census(&mut source, &census, planned)
        .unwrap();
    assert_eq!(released.other_bytes, 1_000 + fixed + planned);
}

#[test]
fn reducing_capacity_below_held_bytes_refuses_until_the_live_hold_is_released() {
    let census = MemoryCensus::new();
    let mut source = prepared(&[0]);
    let planned = planned_bytes(&source, &wgpu::Limits::default(), None, 0);
    let fixed = source.texture_bytes_where(|handle| handle != TextureHandle::from_raw(0));
    let capacity = planned + fixed + 2_000;
    census.set_capacity(capacity + 1);
    let held = census.track_owned(ResourceClass::Mesh, "held", capacity);
    let _reservation = census
        .reserve(ResourceClass::ShadowMap, "reserved", 1)
        .unwrap();
    census.set_capacity(capacity);

    let refused = tiers()
        .apply_to_census(&mut source, &census, planned)
        .unwrap();
    assert!(!refused.fits);
    assert_eq!(census.free(), Some(0));
    assert_eq!(refused.other_bytes, capacity + 1 + planned + fixed);

    drop(held);
    let choice = tiers()
        .apply_to_census(&mut prepared(&[0]), &census, planned)
        .unwrap();
    assert!(choice.fits);
    assert_eq!(choice.other_bytes, 1 + planned + fixed);
    assert_eq!(choice.dropped_levels, 2);
}

#[test]
fn cross_class_resident_total_above_u64_max_cannot_fit_a_texture_tier() {
    let census = MemoryCensus::new();
    let _texture = census.track_owned(ResourceClass::Texture, "held", u64::MAX);
    let _mesh = census.track_owned(ResourceClass::Mesh, "held", 1);
    let choice = tiers()
        .prepare(
            &mut prepared(&[0]),
            Some(u64::MAX),
            census.snapshot().total(),
            0,
        )
        .unwrap();

    assert_eq!(choice.dropped_levels, 2);
    assert!(!choice.fits);
}

#[test]
fn exact_u64_max_resident_total_fits_at_the_maximum_device_budget() {
    let mut source = prepared(&[0]);
    let fixed = source.texture_bytes_where(|handle| handle != TextureHandle::from_raw(0));
    let census = MemoryCensus::new();
    let _mesh = census.track_owned(ResourceClass::Mesh, "held", u64::MAX - fixed - 5_460);
    let choice = tiers()
        .prepare(&mut source, Some(u64::MAX), census.snapshot().total(), 0)
        .unwrap();
    assert_eq!(choice.dropped_levels, 1);
    assert_eq!(choice.kept_bytes, 5_460);
    assert!(choice.fits);
}

#[test]
fn fixed_bytes_crossing_u64_max_with_no_eligible_textures_never_fits() {
    let mut source = prepared(&[]);
    let fixed = source.texture_bytes_where(|_| true);
    let census = MemoryCensus::new();
    let _mesh = census.track_owned(ResourceClass::Mesh, "held", u64::MAX - fixed + 1);
    let choice = tiers()
        .prepare(&mut source, Some(u64::MAX), census.snapshot().total(), 0)
        .unwrap();
    assert_eq!(choice.dropped_levels, 2);
    assert!(!choice.fits);
}

#[test]
fn previous_textures_stay_counted_while_a_replacement_uploads() {
    let census = MemoryCensus::new();
    let _previous = census.track_owned(ResourceClass::Texture, "previous", 30_000);
    let choice = tiers()
        .prepare(
            &mut prepared(&[0, 1]),
            Some(60_000),
            census.snapshot().total(),
            0,
        )
        .unwrap();
    assert_eq!(choice.dropped_levels, 1);
    assert!(choice.fits);
}

#[test]
fn unknown_memory_keeps_authored_levels_and_disabled_policy_has_no_choice() {
    let mut source = prepared(&[0]);
    let choice = tiers().prepare(&mut source, None, 0, 0).unwrap();
    assert_eq!(choice.dropped_levels, 0);
    assert_eq!(choice.saved_bytes(), 0);
    assert_eq!(
        TextureTiers::default().prepare(&mut source, Some(1), 0, 0),
        None
    );
}

#[test]
fn preparation_does_not_publish_a_pending_generations_statistics() {
    let state = tiers();
    let pending = state.prepare(&mut prepared(&[0, 1]), Some(30_000), 0, 0);
    assert!(pending.is_some());
    assert_eq!(state.chosen, None);
}

#[test]
fn texture_edits_with_a_policy_queue_a_complete_tier_recalculation() {
    use worldrunner_render_plan::SceneAppend;
    let source = prepared(&[0]);
    let texture = source.scene().resources().textures()[0].clone();
    let updates = [
        crate::RetainedUpdate::ReplaceTexture {
            handle: TextureHandle::from_raw(0),
            texture: texture.clone(),
        },
        crate::RetainedUpdate::ReplaceResources(worldrunner_render_plan::SceneReplacements {
            textures: vec![(TextureHandle::from_raw(0), texture.clone())],
            meshes: vec![],
        }),
        crate::RetainedUpdate::AppendResources(SceneAppend {
            textures: vec![texture],
            materials: vec![],
            meshes: vec![],
        }),
    ];
    for update in updates {
        let mut options = crate::tests::options();
        options.texture_tiers = tiers().policy;
        let mut host = crate::RetainedHost::new(source.scene().clone(), options).unwrap();
        host.apply(update).unwrap();
        host.stage_render();
        let pending = host.render.readiness.queue.back().unwrap();
        assert!(
            pending.scene.is_some(),
            "texture edits must reselect the tier"
        );
        assert!(pending.edit.is_none());
    }
}

struct Driver;
impl crate::RetainedDriver for Driver {
    fn update(
        &mut self,
        _: &mut crate::RetainedHost,
        _: &crate::RetainedTick,
    ) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn frame_statistics_follow_the_committed_texture_generation() {
    use std::time::{Duration, Instant};
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut options = crate::tests::options();
    options.size = [64, 64];
    options.texture_tiers = tiers().policy;
    let host = crate::RetainedHost::new(prepared(&[0]).scene().clone(), options).unwrap();
    let mut driver = Driver;
    let mut run = host.windowless(&mut driver, None).unwrap();
    run.frame_settled().unwrap();
    let initial = run.host().statistics().unwrap().texture_tier.unwrap();
    assert_eq!(initial.authored_bytes, 21_844);
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    run.host_mut().preparation_hook = Some(Box::new(move || {
        receive.recv_timeout(Duration::from_secs(10)).unwrap();
    }));
    let replacement = super::super::retained_tests::source()
        .resources()
        .textures()[0]
        .clone();
    run.host_mut()
        .apply(crate::RetainedUpdate::ReplaceTexture {
            handle: TextureHandle::from_raw(0),
            texture: replacement,
        })
        .unwrap();
    run.frame_settled().unwrap();
    assert_eq!(run.host().statistics().unwrap().generation, 0);
    assert_eq!(run.host().statistics().unwrap().texture_tier, Some(initial));
    send.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while run.host().statistics().unwrap().generation == 0 {
        run.frame_settled().unwrap();
        run.poll().unwrap();
        assert!(Instant::now() < deadline);
    }
    let choice = run.host().statistics().unwrap().texture_tier.unwrap();
    assert_eq!(choice.authored_bytes, 4);
    assert_eq!(choice.kept_bytes, 4);
    assert_eq!(choice.saved_bytes(), 0);
    run.shutdown().unwrap();
}

fn cube_scene(preparing: bool) -> PreparedScene {
    use worldrunner_render_plan::{SceneResources, SceneSpecularCube, SceneSpecularPreparation};

    let base = prepared(&[]);
    let source =
        SceneSpecularCube::rgba16_float(4, 3, vec![0; (16 + 4 + 1) * 8 * 6].into()).unwrap();
    let cube = if preparing {
        source
            .with_preparation(SceneSpecularPreparation {
                convention: worldrunner_render_plan::SceneSpecularConvention::default(),
                cube_size: 4,
                mip_count: 3,
                samples: 8,
                source_lod_tail: 1,
            })
            .unwrap()
    } else {
        source
    };
    let mut textures = base.scene().resources().textures().to_vec();
    textures.push(SceneTexture::SpecularCube(cube));
    let resources =
        SceneResources::new(textures, base.scene().resources().materials().to_vec()).unwrap();
    let scene = base
        .scene()
        .with_resources(
            resources,
            base.scene().geometry().clone(),
            base.scene().effects().cloned(),
        )
        .unwrap()
        .with_reducible_textures(vec![TextureHandle::from_raw(0)])
        .unwrap();
    PreparedScene::new(&scene).unwrap()
}

fn assert_environment_cube_budget(preparing: bool) {
    let limits = wgpu::Limits::default();
    let mut source = cube_scene(preparing);
    let resident = source
        .resident_allocations()
        .merged()
        .gpu_bytes(&limits)
        .unwrap();
    let transient =
        worldrunner_render_scene::draw::source_environment::transient_allocations(source.scene())
            .unwrap()
            .gpu_bytes(&limits)
            .unwrap();
    // The presentation reserves the resident inventory and preparation together.
    let capacity = resident + transient;
    let expected_other = capacity - 21_844;
    let planned = planned_bytes(&source, &limits, None, 0);
    let census = MemoryCensus::new();
    census.set_capacity(capacity);
    let exact = tiers()
        .apply_to_census(&mut source, &census, planned)
        .unwrap();
    census.set_capacity(capacity - 1);
    let short = tiers()
        .apply_to_census(&mut cube_scene(preparing), &census, planned)
        .unwrap();
    assert_eq!(
        (exact.other_bytes, exact.dropped_levels),
        (expected_other, 0)
    );
    assert_eq!(
        (short.other_bytes, short.dropped_levels),
        (expected_other, 1)
    );
    assert!(exact.fits && short.fits);
    assert_eq!((exact.kept_bytes, short.kept_bytes), (21_844, 5_460));
}

#[test]
fn prefiltered_specular_cube_counts_its_six_face_output_once_for_tiering() {
    assert_environment_cube_budget(false);
}

#[test]
fn runtime_filtered_specular_cube_counts_gpu_preparation_without_cpu_staging() {
    assert_environment_cube_budget(true);
}

/// Leave every terrain texture fixed. Only the extra 64 by 64 chain may lose levels.
fn layered_tier_scene() -> worldrunner_render_plan::RenderScene {
    let base = crate::retained::layered_scene();
    let mut textures = base.resources().textures().to_vec();
    let extra = TextureHandle::from_raw(u32::try_from(textures.len()).unwrap());
    textures.push(prepared(&[0]).scene().resources().textures()[0].clone());
    let resources = worldrunner_render_plan::SceneResources::new(
        textures,
        base.resources().materials().to_vec(),
    )
    .unwrap();
    base.with_resources(resources, base.geometry().clone(), base.effects().cloned())
        .unwrap()
        .with_reducible_textures(vec![extra])
        .unwrap()
}

/// Size the pool independently of the tier estimate. The unpaged scene already owns the source.
fn with_exact_page_budget(
    scene: &worldrunner_render_plan::RenderScene,
    limits: &wgpu::Limits,
) -> (PreparedScene, u64) {
    let terrain = scene.terrain().unwrap();
    let policy = terrain.page_policy().unwrap();
    let unpaged = terrain.clone().with_page_policy(None).unwrap();
    let bytes = |terrain| {
        let scene = scene.with_terrain(terrain).unwrap();
        PreparedScene::new(&scene)
            .unwrap()
            .resident_bytes_besides_textures(limits)
            .unwrap()
    };
    let bare = bytes(None);
    let source = bytes(Some(unpaged.into())) - bare;
    assert!(source > 0);
    let settings = policy.settings();
    let slots = policy.slots();
    let pool = settings
        .layout(slots, 3)
        .unwrap()
        .total_bytes(source)
        .unwrap();
    let exact = worldrunner_render_plan::TerrainPagePolicy::new(settings, slots, pool).unwrap();
    let paged = terrain.clone().with_page_policy(Some(exact)).unwrap();
    let scene = scene.with_terrain(Some(paged.into())).unwrap();
    (PreparedScene::new(&scene).unwrap(), bare + pool)
}

#[test]
fn a_layered_page_pool_counts_its_source_once_when_choosing_the_texture_tier() {
    const LIVE: u64 = 4_096;
    const RESERVED: u64 = 512;
    const REPLACEMENT: u64 = 1_024;
    const AUTHORED: u64 = 21_844;
    let limits = wgpu::Limits::default();
    let fixed = PreparedScene::new(&crate::retained::layered_scene())
        .unwrap()
        .texture_bytes_where(|_| true);
    assert!(fixed > 0);
    let scene = layered_tier_scene();
    let (mut incoming, expected) = with_exact_page_budget(&scene, &limits);
    let other = LIVE + RESERVED + REPLACEMENT + fixed + expected;
    let census = MemoryCensus::new();
    census.set_capacity(other + AUTHORED);
    let _live = census.track_owned(ResourceClass::TerrainPage, "old terrain", LIVE);
    let _reserved = census
        .reserve(ResourceClass::Mesh, "pending upload", RESERVED)
        .unwrap();
    let planned = planned_bytes(&incoming, &limits, None, REPLACEMENT);
    let exact = tiers()
        .apply_to_census(&mut incoming, &census, planned)
        .unwrap();
    census.set_capacity(other + AUTHORED - 1);
    let mut retry = PreparedScene::new(incoming.scene()).unwrap();
    let short = tiers()
        .apply_to_census(&mut retry, &census, planned)
        .unwrap();

    assert_eq!((exact.dropped_levels, short.dropped_levels), (0, 1));
    assert_eq!((exact.kept_bytes, short.kept_bytes), (AUTHORED, 5_460));
    for choice in [exact, short] {
        assert_eq!(choice.authored_bytes, AUTHORED);
        assert_eq!(choice.other_bytes, other);
        assert!(choice.fits);
    }
}
