use super::*;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, FeaturePass, FrameState, GameFeatureId,
    GameOrder, GamePassId, GraphError, PassEntry, ResourceRef,
};

fn id(feature: &'static str, pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: GameFeatureId::new(feature),
        pass,
        index,
    }
}

fn game_pass(
    id: GamePassId,
    prefix: bool,
    over_stock_gbuffer: bool,
    state: Option<FrameState>,
    reads: Vec<ResourceRef>,
    write: Option<ResourceRef>,
    over: Vec<GameFeatureId>,
) -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::Game(id));
    pass.game = Some(GameOrder {
        prefix,
        over_stock_gbuffer,
        state,
        reads,
        over,
    });
    if let Some(resource) = write {
        pass.color = Some(AttachmentDeclaration {
            resource,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size: [8, 8],
            samples: 1,
            load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
            store: wgpu::StoreOp::Store,
            read_only: false,
        });
    }
    pass
}

fn state_pass(id: GamePassId, state: FrameState) -> PassDeclaration {
    game_pass(id, false, false, Some(state), Vec::new(), None, Vec::new())
}

fn ordered_state_pass(
    id: GamePassId,
    state: FrameState,
    resource: ResourceRef,
    over: Option<GameFeatureId>,
) -> PassDeclaration {
    game_pass(
        id,
        false,
        false,
        Some(state),
        Vec::new(),
        Some(resource),
        over.into_iter().collect(),
    )
}

fn entries(passes: &[PassDeclaration]) -> Vec<PassEntry> {
    passes.iter().map(PassDeclaration::entry).collect()
}

fn every_role() -> Vec<PassSlot> {
    let mut slots = Vec::new();
    slots.extend((0..4).map(PassSlot::ShadowCasters));
    slots.push(PassSlot::DepthNormalPrepass);
    slots.push(PassSlot::DeferredGbuffer);
    slots.extend((0..3).map(PassSlot::DepthPyramid));
    slots.extend((0..3).map(PassSlot::OcclusionMetadata));
    slots.extend([
        PassSlot::Ssao,
        PassSlot::SsaoBlurHorizontal,
        PassSlot::SsaoBlur,
        PassSlot::Celestial,
        PassSlot::DeferredLighting,
        PassSlot::Opaque,
        PassSlot::ContourIds,
        PassSlot::AfterOpaqueSnapshot,
        PassSlot::AfterOpaqueDepth,
        PassSlot::TransparentWater,
        PassSlot::TransparentWaterMask,
        PassSlot::TransparentAlpha,
        PassSlot::AfterWaterDepth,
    ]);
    slots.extend((0..3).map(PassSlot::ReflectionDepthPyramid));
    slots.push(PassSlot::ReflectionTrace);
    slots.extend((0..3).map(PassSlot::ReflectionMip));
    slots.push(PassSlot::ScreenSpaceAfterTransparent);
    slots
}

fn ordered(slots: &[PassSlot]) -> Vec<PassSlot> {
    let mut passes: Vec<_> = slots
        .iter()
        .map(|slot| PassDeclaration::new(*slot))
        .collect();
    forward_order(&mut passes, &[], &[], None).unwrap();
    passes.iter().map(|pass| pass.slot).collect()
}

#[test]
fn the_forward_sequence_is_the_one_documented_above() {
    use PassSlot::*;
    let expected = [
        ShadowCasters(0),
        ShadowCasters(1),
        DepthNormalPrepass,
        DeferredGbuffer,
        DepthPyramid(0),
        DepthPyramid(1),
        OcclusionMetadata(0),
        OcclusionMetadata(1),
        Ssao,
        SsaoBlurHorizontal,
        SsaoBlur,
        Celestial,
        DeferredLighting,
        Opaque,
        ContourIds,
        AfterOpaqueSnapshot,
        AfterOpaqueDepth,
        TransparentWater,
        TransparentWaterMask,
        TransparentAlpha,
        AfterWaterDepth,
        ReflectionDepthPyramid(0),
        ReflectionDepthPyramid(1),
        ReflectionTrace,
        ReflectionMip(0),
        ReflectionMip(1),
        ScreenSpaceAfterTransparent,
    ];
    let mut reversed = expected.to_vec();
    reversed.reverse();
    assert_eq!(ordered(&reversed), expected);
}

#[test]
fn every_arrangement_matches_the_order_the_frame_had_when_it_sorted_by_enum() {
    let mut sorted = every_role();
    sorted.sort();
    let roles = every_role();
    for rotation in 0..roles.len() {
        let mut arranged = roles.clone();
        arranged.rotate_left(rotation);
        assert_eq!(ordered(&arranged), sorted, "rotated by {rotation}");
        arranged.reverse();
        assert_eq!(
            ordered(&arranged),
            sorted,
            "rotated by {rotation}, reversed"
        );
    }
}

#[test]
fn positions_compare_the_way_the_enum_did() {
    let roles = every_role();
    for first in &roles {
        for second in &roles {
            assert_eq!(
                forward_position(*first).cmp(&forward_position(*second)),
                first.cmp(second),
                "{first:?} against {second:?}"
            );
        }
    }
}

#[test]
fn a_role_that_appears_twice_keeps_its_occurrence_order() {
    let mut passes = vec![
        PassDeclaration::nth(PassSlot::Opaque, 1),
        PassDeclaration::new(PassSlot::TransparentWater),
        PassDeclaration::nth(PassSlot::Opaque, 0),
    ];
    forward_order(&mut passes, &[], &[], None).unwrap();
    assert_eq!(
        entries(&passes),
        [
            PassEntry::new(PassSlot::Opaque),
            PassEntry::nth(PassSlot::Opaque, 1),
            PassEntry::new(PassSlot::TransparentWater),
        ]
    );
}

#[test]
fn the_games_passes_after_the_depth_prepass_run_before_its_readers() {
    let depth = ResourceRef::new("prefix depth");
    let color = ResourceRef::new("prefix colour");
    let first = id("prefix", "draw", 0);
    let second = id("prefix", "draw", 1);
    let mut prepass = PassDeclaration::new(PassSlot::DepthNormalPrepass);
    prepass.depth = Some(depth_attachment(depth, false));
    let mut passes = vec![
        PassDeclaration::new(PassSlot::Ssao),
        game_pass(
            first,
            true,
            false,
            None,
            Vec::new(),
            Some(color),
            Vec::new(),
        ),
        PassDeclaration::new(PassSlot::OcclusionMetadata(0)),
        PassDeclaration::new(PassSlot::DepthPyramid(0)),
        game_pass(
            second,
            true,
            false,
            None,
            Vec::new(),
            Some(color),
            Vec::new(),
        ),
        prepass,
        PassDeclaration::new(PassSlot::ShadowCasters(0)),
        PassDeclaration::new(PassSlot::Opaque),
    ];
    forward_order(&mut passes, &[], &[], None).unwrap();
    assert_eq!(
        entries(&passes),
        [
            PassEntry::new(PassSlot::ShadowCasters(0)),
            PassEntry::new(PassSlot::DepthNormalPrepass),
            PassEntry::new(PassSlot::Game(first)),
            PassEntry::new(PassSlot::Game(second)),
            PassEntry::new(PassSlot::DepthPyramid(0)),
            PassEntry::new(PassSlot::OcclusionMetadata(0)),
            PassEntry::new(PassSlot::Ssao),
            PassEntry::new(PassSlot::Opaque),
        ]
    );
}

fn depth_attachment(resource: ResourceRef, read_only: bool) -> AttachmentDeclaration {
    AttachmentDeclaration {
        resource,
        format: wgpu::TextureFormat::Depth32Float,
        size: [8, 8],
        samples: 1,
        load: AttachmentLoad::Load,
        store: wgpu::StoreOp::Store,
        read_only,
    }
}

#[test]
fn the_games_passes_sit_around_opaque_transparency_and_the_screen_space_tail() {
    let under = id("under", "draw", 0);
    let under_second = id("under", "draw", 1);
    let over = id("over", "draw", 0);
    let transparent = id("transparent", "draw", 0);
    let mut passes = vec![
        state_pass(transparent, FrameState::OverTransparency),
        PassDeclaration::new(PassSlot::ScreenSpaceAfterTransparent),
        state_pass(over, FrameState::OverOpaque),
        PassDeclaration::new(PassSlot::ContourIds),
        PassDeclaration::new(PassSlot::Opaque),
        state_pass(under, FrameState::UnderOpaque),
        state_pass(under_second, FrameState::UnderOpaque),
        PassDeclaration::new(PassSlot::ReflectionDepthPyramid(0)),
        PassDeclaration::new(PassSlot::Celestial),
        PassDeclaration::new(PassSlot::AfterWaterDepth),
    ];
    forward_order(&mut passes, &[], &[], None).unwrap();
    assert_eq!(
        entries(&passes),
        [
            PassEntry::new(PassSlot::Celestial),
            PassEntry::new(PassSlot::Game(under)),
            PassEntry::new(PassSlot::Game(under_second)),
            PassEntry::new(PassSlot::Opaque),
            PassEntry::new(PassSlot::Game(over)),
            PassEntry::new(PassSlot::ContourIds),
            PassEntry::new(PassSlot::AfterWaterDepth),
            PassEntry::new(PassSlot::Game(transparent)),
            PassEntry::new(PassSlot::ReflectionDepthPyramid(0)),
            PassEntry::new(PassSlot::ScreenSpaceAfterTransparent),
        ]
    );
}

#[test]
fn the_pass_after_opaque_snapshots_follows_every_snapshot_writer_and_precedes_transparency() {
    let opaque_overlay = id("opaque-overlay", "draw", 0);
    let first = id("snapshot-first", "draw", 0);
    let second = id("snapshot-second", "draw", 0);
    let later = id("later", "draw", 0);
    let snapshot_colour = ResourceRef::new("snapshot game colour");
    let passes = vec![
        PassDeclaration::new(PassSlot::TransparentWater),
        PassDeclaration::new(PassSlot::TransparentWaterMask),
        game_pass(
            second,
            false,
            false,
            Some(FrameState::OverSnapshots),
            Vec::new(),
            Some(snapshot_colour),
            vec![first.feature],
        ),
        PassDeclaration::new(PassSlot::AfterWaterDepth),
        PassDeclaration::new(PassSlot::AfterOpaqueDepth),
        state_pass(later, FrameState::OverTransparency),
        game_pass(
            first,
            false,
            false,
            Some(FrameState::OverSnapshots),
            Vec::new(),
            Some(snapshot_colour),
            Vec::new(),
        ),
        PassDeclaration::new(PassSlot::AfterOpaqueSnapshot),
        PassDeclaration::new(PassSlot::ContourIds),
        state_pass(opaque_overlay, FrameState::OverOpaque),
        PassDeclaration::new(PassSlot::Opaque),
    ];
    for rotation in 0..passes.len() {
        let mut arranged = passes.clone();
        arranged.rotate_left(rotation);
        forward_order(&mut arranged, &[], &[], None).unwrap();
        assert_eq!(
            entries(&arranged),
            [
                PassEntry::new(PassSlot::Opaque),
                PassEntry::new(PassSlot::Game(opaque_overlay)),
                PassEntry::new(PassSlot::ContourIds),
                PassEntry::new(PassSlot::AfterOpaqueSnapshot),
                PassEntry::new(PassSlot::AfterOpaqueDepth),
                PassEntry::new(PassSlot::Game(first)),
                PassEntry::new(PassSlot::Game(second)),
                PassEntry::new(PassSlot::TransparentWater),
                PassEntry::new(PassSlot::TransparentWaterMask),
                PassEntry::new(PassSlot::AfterWaterDepth),
                PassEntry::new(PassSlot::Game(later)),
            ],
            "rotated by {rotation}"
        );
    }
}

#[test]
fn the_pass_before_post_follows_every_other_pass_of_the_frame() {
    let game = [
        id("prefix", "draw", 0),
        id("under", "draw", 0),
        id("over", "draw", 0),
        id("snapshots", "draw", 0),
        id("transparent", "draw", 0),
    ];
    let final_first = id("final-first", "draw", 0);
    let final_second = id("final-second", "draw", 0);
    let game_colour = ResourceRef::new("game ordering colour");
    let mut authored: Vec<_> = every_role().into_iter().map(PassDeclaration::new).collect();
    authored.extend([
        game_pass(
            game[0],
            true,
            false,
            None,
            Vec::new(),
            Some(game_colour),
            Vec::new(),
        ),
        ordered_state_pass(
            game[1],
            FrameState::UnderOpaque,
            game_colour,
            Some(game[0].feature),
        ),
        ordered_state_pass(
            game[2],
            FrameState::OverOpaque,
            game_colour,
            Some(game[1].feature),
        ),
        ordered_state_pass(
            game[3],
            FrameState::OverSnapshots,
            game_colour,
            Some(game[2].feature),
        ),
        ordered_state_pass(
            game[4],
            FrameState::OverTransparency,
            game_colour,
            Some(game[3].feature),
        ),
    ]);
    let earlier = authored.len();
    authored.extend([
        ordered_state_pass(
            final_first,
            FrameState::Final,
            game_colour,
            Some(game[4].feature),
        ),
        ordered_state_pass(
            final_second,
            FrameState::Final,
            game_colour,
            Some(final_first.feature),
        ),
    ]);
    for rotation in 0..authored.len() {
        let mut arranged = authored.clone();
        arranged.rotate_left(rotation);
        forward_order(&mut arranged, &[], &[], None).unwrap();
        let ordered_entries = entries(&arranged);
        assert_eq!(
            &ordered_entries[earlier..],
            &[
                PassEntry::new(PassSlot::Game(final_first)),
                PassEntry::new(PassSlot::Game(final_second)),
            ],
            "rotated by {rotation}"
        );
        assert_eq!(
            ordered_entries[earlier - 1],
            PassEntry::new(PassSlot::ScreenSpaceAfterTransparent),
            "rotated by {rotation}"
        );
    }
}

#[test]
fn contours_follow_all_opaque_occurrences_before_the_snapshot() {
    let mut passes = vec![
        PassDeclaration::new(PassSlot::AfterOpaqueSnapshot),
        PassDeclaration::nth(PassSlot::Opaque, 7),
        PassDeclaration::nth(PassSlot::ContourIds, 1),
        PassDeclaration::new(PassSlot::Opaque),
        PassDeclaration::new(PassSlot::ContourIds),
    ];
    forward_order(&mut passes, &[], &[], None).unwrap();
    assert_eq!(
        entries(&passes),
        [
            PassEntry::new(PassSlot::Opaque),
            PassEntry::nth(PassSlot::Opaque, 7),
            PassEntry::new(PassSlot::ContourIds),
            PassEntry::nth(PassSlot::ContourIds, 1),
            PassEntry::new(PassSlot::AfterOpaqueSnapshot),
        ]
    );
}

fn reflection_declaration(slots: impl IntoIterator<Item = PassSlot>) -> FeatureDeclaration {
    FeatureDeclaration {
        passes: slots.into_iter().map(FeaturePass::new).collect(),
        effects: vec!["SSR"],
    }
}

#[test]
fn stock_ssr_orders_early_without_moving_a_caller_late_reflection_trace() {
    use PassSlot::*;
    let stock = PassEntry::new;
    let caller_trace = PassEntry::nth(ReflectionTrace, 7);
    let caller_mip = stock(ReflectionMip(2));
    let caller_resolve = PassEntry::nth(ReflectionResolve, 7);
    let caller_depth = PassEntry::nth(ReflectionDepthPyramid(0), 7);
    let late_game = id("late", "producer", 0);
    let expected = [
        stock(Opaque),
        stock(BeforeAlphaDepth),
        stock(ReflectionDepthPyramid(0)),
        stock(ReflectionTrace),
        stock(ReflectionMip(1)),
        stock(ReflectionResolve),
        PassEntry::STOCK_MESH_ALPHA,
        stock(AfterWaterDepth),
        PassEntry::new(Game(late_game)),
        caller_depth,
        caller_trace,
        caller_mip,
        caller_resolve,
    ];
    let mut passes: Vec<_> = expected
        .iter()
        .rev()
        .filter(|entry| entry.slot() != Game(late_game))
        .map(|entry| PassDeclaration::nth(entry.slot(), entry.occurrence()))
        .collect();
    passes.push(game_pass(
        late_game,
        false,
        false,
        Some(FrameState::OverTransparency),
        Vec::new(),
        None,
        Vec::new(),
    ));
    let reflection = reflection_declaration(expected[2..6].iter().map(|entry| entry.slot()));
    forward_order(&mut passes, &[], &[], Some(&reflection)).unwrap();
    assert_eq!(entries(&passes), expected);
}

#[test]
fn graph_refusal_preserves_the_pass_list() {
    let target = ResourceRef::new("scene colour");
    let mut opaque = PassDeclaration::new(PassSlot::Opaque);
    opaque.color = Some(AttachmentDeclaration {
        resource: target,
        format: wgpu::TextureFormat::Rgba8Unorm,
        size: [8, 8],
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    let reader = id("missing-state", "writer", 0);
    let game = game_pass(
        reader,
        false,
        false,
        None,
        Vec::new(),
        Some(target),
        Vec::new(),
    );
    let mut passes = vec![game, opaque];
    let before = passes.clone();
    assert_eq!(
        forward_order(&mut passes, &[], &[], None),
        Err(FrameError::from(GraphError::MissingState(reader)))
    );
    assert_eq!(passes, before);
}

#[test]
fn duplicate_game_pass_ids_with_different_occurrences_are_refused_unchanged() {
    let duplicate = id("duplicate", "pass", 0);
    let mut passes = vec![
        PassDeclaration::nth(PassSlot::Game(duplicate), 1),
        state_pass(duplicate, FrameState::Final),
    ];
    let before = passes.clone();
    assert_eq!(
        forward_order(&mut passes, &[], &[], None),
        Err(FrameError::DuplicatePass(PassEntry::new(PassSlot::Game(
            duplicate
        ))))
    );
    assert_eq!(passes, before);
}

#[test]
fn read_only_depth_is_a_dependency_on_the_depth_writer() {
    let resource = ResourceRef::new("depth");
    let mut prepass = PassDeclaration::new(PassSlot::DepthNormalPrepass);
    prepass.depth = Some(depth_attachment(resource, false));
    let mut reader = PassDeclaration::new(PassSlot::Game(id("depth-reader", "read", 0)));
    reader.depth = Some(depth_attachment(resource, true));
    let mut passes = vec![reader, prepass];
    forward_order(&mut passes, &[], &[], None).unwrap();
    assert_eq!(passes[0].slot, PassSlot::DepthNormalPrepass);
}

#[test]
fn declared_states_keep_their_stock_windows() {
    let under = id("under-window", "draw", 0);
    let over = id("over-window", "draw", 0);
    let mut passes = vec![
        state_pass(over, FrameState::OverOpaque),
        PassDeclaration::new(PassSlot::Opaque),
        state_pass(under, FrameState::UnderOpaque),
    ];
    forward_order(&mut passes, &[], &[], None).unwrap();
    assert_eq!(
        entries(&passes),
        [
            PassEntry::new(PassSlot::Game(under)),
            PassEntry::new(PassSlot::Opaque),
            PassEntry::new(PassSlot::Game(over)),
        ]
    );
}

#[test]
fn listed_order_keeps_passes_of_one_feature_in_that_order() {
    let resource = ResourceRef::new("ordered colour");
    let first = id("ordered", "same", 0);
    let second = id("ordered", "same", 1);
    let mut passes = vec![
        game_pass(
            second,
            false,
            false,
            Some(FrameState::Final),
            Vec::new(),
            Some(resource),
            Vec::new(),
        ),
        game_pass(
            first,
            false,
            false,
            Some(FrameState::Final),
            Vec::new(),
            Some(resource),
            Vec::new(),
        ),
    ];
    forward_order(&mut passes, &[], &[], None).unwrap();
    assert_eq!(
        entries(&passes),
        [
            PassEntry::new(PassSlot::Game(second)),
            PassEntry::new(PassSlot::Game(first))
        ]
    );
}

#[test]
fn unrelated_game_passes_keep_the_planner_tie_break() {
    let earlier = id("unrelated-a", "draw", 0);
    let later = id("unrelated-b", "draw", 0);
    let mut passes = vec![
        game_pass(later, false, false, None, Vec::new(), None, Vec::new()),
        game_pass(earlier, false, false, None, Vec::new(), None, Vec::new()),
    ];
    forward_order(&mut passes, &[], &[], None).unwrap();
    assert_eq!(
        entries(&passes),
        [
            PassEntry::new(PassSlot::Game(later)),
            PassEntry::new(PassSlot::Game(earlier)),
        ]
    );
}

#[test]
fn retained_contents_satisfy_a_read_without_a_frame_writer() {
    let resource = ResourceRef::new("retained");
    let reader = id("reader", "read", 0);
    let mut pass = game_pass(reader, false, false, None, vec![resource], None, Vec::new());
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("retained ordering test"),
        size: wgpu::Extent3d {
            width: 8,
            height: 8,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let retained = AttachmentView::new(resource, &texture)
        .unwrap()
        .with_retained_contents();
    forward_order(std::slice::from_mut(&mut pass), &[], &[retained], None).unwrap();
    assert_eq!(PassEntry::new(PassSlot::Game(reader)), pass.entry());

    let mut unretained_pass =
        game_pass(reader, false, false, None, vec![resource], None, Vec::new());
    let unretained = AttachmentView::new(resource, &texture).unwrap();
    assert_eq!(
        forward_order(
            std::slice::from_mut(&mut unretained_pass),
            &[],
            &[unretained],
            None
        ),
        Err(FrameError::MissingProducer(resource))
    );
}

#[test]
fn game_compute_passes_order_without_opaque_or_prepass() {
    let resource = ResourceRef::new("compute output");
    let first_id = id("compute", "step", 0);
    let second_id = id("compute", "step", 1);
    let second_pass = PassDeclaration::compute_pass(
        PassSlot::Game(second_id),
        0,
        vec![worldrunner_render_post::StorageWrite::new(
            resource,
            wgpu::TextureFormat::Rgba8Unorm,
            [8, 8],
        )],
    );
    let first_pass = PassDeclaration::compute_pass(
        PassSlot::Game(first_id),
        0,
        vec![worldrunner_render_post::StorageWrite::new(
            resource,
            wgpu::TextureFormat::Rgba8Unorm,
            [8, 8],
        )],
    );
    let mut passes = vec![second_pass, first_pass];
    forward_order(&mut passes, &[], &[], None).unwrap();
    assert_eq!(
        entries(&passes),
        [
            PassEntry::new(PassSlot::Game(second_id)),
            PassEntry::new(PassSlot::Game(first_id))
        ]
    );
}

#[test]
fn a_remembered_order_arranges_the_same_passes_listed_another_way() {
    let listed = vec![
        state_pass(id("game", "over", 0), FrameState::OverOpaque),
        PassDeclaration::new(PassSlot::Opaque),
        PassDeclaration::new(PassSlot::DepthNormalPrepass),
    ];
    let mut orders = OrderMemo::default();
    let mut first = listed.clone();
    forward_order_remembered(&mut first, &[], &[], None, &mut orders).unwrap();
    let mut second = listed;
    second.reverse();
    forward_order_remembered(&mut second, &[], &[], None, &mut orders).unwrap();
    assert_eq!(entries(&second), entries(&first));
    assert_eq!(orders.computed(), 1);
}

#[test]
fn a_repeated_game_pass_is_refused_after_its_order_was_remembered() {
    let game = id("game", "over", 0);
    let mut passes = vec![
        PassDeclaration::new(PassSlot::Opaque),
        state_pass(game, FrameState::OverOpaque),
    ];
    let mut orders = OrderMemo::default();
    forward_order_remembered(&mut passes, &[], &[], None, &mut orders).unwrap();
    let mut repeated = passes.clone();
    repeated.push(state_pass(game, FrameState::OverOpaque));
    assert_eq!(
        forward_order_remembered(&mut repeated, &[], &[], None, &mut orders),
        Err(FrameError::DuplicatePass(PassEntry::new(PassSlot::Game(
            game
        ))))
    );
    forward_order_remembered(&mut passes, &[], &[], None, &mut orders).unwrap();
    assert_eq!(orders.computed(), 1, "the refusal never reached the graph");
}
