//! The forward frame's pass sequence, written once.
//!
//! Features contribute their passes from several places (the scene, shadows, SSAO,
//! celestial meshes, snapshots, water, reflections), so the frame is collected first and
//! ordered here. The render-post executor runs the list it is given in the order it is
//! given; nothing downstream sorts.
#[cfg(test)]
use worldrunner_render_post::GamePlace;
use worldrunner_render_post::{FeatureDeclaration, PassDeclaration, PassSlot};

/// Where a role sits in the forward frame, as `(stage, layer)`.
///
/// The match has no wildcard arm, so a new `PassSlot` cannot compile until its place in the
/// forward frame is chosen here. The sequence is:
///
/// 1. shadow caster layers, by layer
/// 2. the depth/normal prepass, then the game's passes after it
/// 3. the depth pyramid, by level
/// 4. occlusion metadata, by level
/// 5. SSAO, its horizontal blur, its final blur
/// 6. celestial radiance
/// 7. the game's passes before Opaque
/// 8. opaque
/// 9. the game's passes after Opaque
/// 10. visible contour IDs, then the opaque colour and depth snapshots
/// 11. the game's passes after the opaque snapshots
/// 12. water, then the water mask
///     With stock mesh blends, the reflection snapshot, pyramid, trace, mips and resolve
///     run here, before alpha.
/// 13. transparent alpha, by occurrence
/// 14. the post-water depth
/// 15. the game's passes after the transparent passes
/// 16. the reflection depth pyramid, by level
/// 17. the reflection trace, then reflection mips by level
/// 18. the screen-space pass after transparency
/// 19. the game's passes before post, after every other pass that writes the scene colour
///
/// The game's passes are the only roles whose place is not their position in the `PassSlot`
/// enum; within one place they keep the order of their entries' occurrences.
pub(crate) const fn forward_position(slot: PassSlot) -> (u8, u32) {
    slot.forward_position()
}

/// Puts the collected passes of one forward frame into execution order. Entries of the same
/// role keep their occurrence order.
pub(super) fn forward_order(passes: &mut [PassDeclaration]) {
    with_pre_alpha_reflections(passes, None);
}

/// The SSR planner supplies the entries it owns when composing before mesh alpha. Other
/// occurrences of the same roles keep their regular forward positions.
pub(super) fn with_pre_alpha_reflections(
    passes: &mut [PassDeclaration],
    early: Option<&FeatureDeclaration>,
) {
    passes.sort_by_key(|pass| {
        let pre_alpha = early.is_some_and(|stock| {
            stock
                .passes
                .iter()
                .any(|stock| stock.entry() == pass.entry())
        });
        (pass.slot.forward_order(pre_alpha), pass.occurrence)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One of every role, with several levels of the indexed roles.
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
        forward_order(&mut passes);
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

    /// The frame used to sort by the `PassSlot` enum; the explicit sequence must not move
    /// any pass relative to that, whatever order the features contributed them in.
    #[test]
    fn every_arrangement_matches_the_order_the_frame_had_when_it_sorted_by_enum() {
        let sorted = {
            let mut slots = every_role();
            slots.sort();
            slots
        };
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

    /// Callers that place a pass relative to a role compare positions, not the enum.
    #[test]
    fn positions_compare_the_way_the_enum_did() {
        let roles = every_role();
        for a in &roles {
            for b in &roles {
                assert_eq!(
                    forward_position(*a).cmp(&forward_position(*b)),
                    a.cmp(b),
                    "{a:?} against {b:?}"
                );
            }
        }
    }

    #[test]
    fn reflection_depth_and_composition_precede_alpha_but_game_depth_follows_it() {
        use PassSlot::*;
        let expected = [
            TransparentWater,
            BeforeAlphaDepth,
            ReflectionDepthPyramid(0),
            ReflectionTrace,
            ReflectionMip(1),
            ReflectionResolve,
            TransparentAlpha,
            AfterWaterDepth,
            Game(GamePlace::AfterTransparent),
            ScreenSpaceAfterTransparent,
        ];
        let reflection = reflection_declaration(expected[2..6].iter().copied());
        let mut passes: Vec<_> = expected
            .iter()
            .rev()
            .map(|&slot| PassDeclaration::new(slot))
            .collect();
        with_pre_alpha_reflections(&mut passes, Some(&reflection));
        assert_eq!(
            passes.iter().map(|pass| pass.slot).collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn a_role_that_appears_twice_keeps_its_occurrence_order() {
        let mut passes = vec![
            PassDeclaration::nth(PassSlot::Opaque, 1),
            PassDeclaration::new(PassSlot::TransparentWater),
            PassDeclaration::nth(PassSlot::Opaque, 0),
        ];
        forward_order(&mut passes);
        assert_eq!(
            passes
                .iter()
                .map(PassDeclaration::entry)
                .collect::<Vec<_>>(),
            [
                worldrunner_render_post::PassEntry::nth(PassSlot::Opaque, 0),
                worldrunner_render_post::PassEntry::nth(PassSlot::Opaque, 1),
                worldrunner_render_post::PassEntry::new(PassSlot::TransparentWater),
            ]
        );
    }

    /// The game's passes after the depth prepass run before every reader of the prepass: the
    /// depth pyramid, the occlusion metadata and SSAO, and keep occurrence order.
    #[test]
    fn the_games_passes_after_the_depth_prepass_run_before_its_readers() {
        use worldrunner_render_post::PassEntry;
        let game =
            |occurrence| PassEntry::nth(PassSlot::Game(GamePlace::AfterDepthPrepass), occurrence);
        let stock = |slot| PassEntry::new(slot);
        let mut passes: Vec<_> = [
            stock(PassSlot::Ssao),
            game(1),
            stock(PassSlot::OcclusionMetadata(0)),
            stock(PassSlot::DepthPyramid(0)),
            game(0),
            stock(PassSlot::DepthNormalPrepass),
            stock(PassSlot::ShadowCasters(0)),
            stock(PassSlot::Opaque),
        ]
        .into_iter()
        .map(|entry| PassDeclaration::nth(entry.slot(), entry.occurrence()))
        .collect();
        forward_order(&mut passes);
        assert_eq!(
            passes
                .iter()
                .map(PassDeclaration::entry)
                .collect::<Vec<_>>(),
            [
                stock(PassSlot::ShadowCasters(0)),
                stock(PassSlot::DepthNormalPrepass),
                game(0),
                game(1),
                stock(PassSlot::DepthPyramid(0)),
                stock(PassSlot::OcclusionMetadata(0)),
                stock(PassSlot::Ssao),
                stock(PassSlot::Opaque),
            ]
        );
    }

    /// The game's places are not where the enum puts them: they sit around Opaque, after the
    /// transparent passes and before the screen-space tail, and keep occurrence order.
    #[test]
    fn the_games_places_sit_around_opaque_the_transparent_passes_and_the_screen_space_tail() {
        use worldrunner_render_post::PassEntry;
        let game = |place, occurrence| PassEntry::nth(PassSlot::Game(place), occurrence);
        let stock = |slot| PassEntry::new(slot);
        let mut passes: Vec<_> = [
            game(GamePlace::AfterTransparent, 0),
            stock(PassSlot::ScreenSpaceAfterTransparent),
            game(GamePlace::AfterOpaque, 0),
            stock(PassSlot::ContourIds),
            stock(PassSlot::Opaque),
            game(GamePlace::BeforeOpaque, 1),
            stock(PassSlot::ReflectionDepthPyramid(0)),
            game(GamePlace::BeforeOpaque, 0),
            stock(PassSlot::Celestial),
            stock(PassSlot::AfterWaterDepth),
        ]
        .into_iter()
        .map(|entry| PassDeclaration::nth(entry.slot(), entry.occurrence()))
        .collect();
        forward_order(&mut passes);
        assert_eq!(
            passes
                .iter()
                .map(PassDeclaration::entry)
                .collect::<Vec<_>>(),
            [
                stock(PassSlot::Celestial),
                game(GamePlace::BeforeOpaque, 0),
                game(GamePlace::BeforeOpaque, 1),
                stock(PassSlot::Opaque),
                game(GamePlace::AfterOpaque, 0),
                stock(PassSlot::ContourIds),
                stock(PassSlot::AfterWaterDepth),
                game(GamePlace::AfterTransparent, 0),
                stock(PassSlot::ReflectionDepthPyramid(0)),
                stock(PassSlot::ScreenSpaceAfterTransparent),
            ]
        );
    }

    /// The place after the snapshots is behind every writer of an opaque snapshot, and in front of
    /// everything transparent, whatever order the features contributed their passes in.
    #[test]
    fn the_place_after_the_opaque_snapshots_follows_every_snapshot_writer_and_precedes_transparency()
     {
        use worldrunner_render_post::PassEntry;
        let game = |occurrence| {
            PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaqueSnapshots), occurrence)
        };
        let stock = |slot| PassEntry::new(slot);
        let authored = [
            stock(PassSlot::TransparentWater),
            stock(PassSlot::TransparentWaterMask),
            game(1),
            stock(PassSlot::AfterWaterDepth),
            stock(PassSlot::AfterOpaqueDepth),
            PassEntry::nth(PassSlot::Game(GamePlace::AfterTransparent), 0),
            game(0),
            stock(PassSlot::AfterOpaqueSnapshot),
            stock(PassSlot::ContourIds),
            PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaque), 0),
            stock(PassSlot::Opaque),
        ];
        let expected = [
            stock(PassSlot::Opaque),
            PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaque), 0),
            stock(PassSlot::ContourIds),
            stock(PassSlot::AfterOpaqueSnapshot),
            stock(PassSlot::AfterOpaqueDepth),
            game(0),
            game(1),
            stock(PassSlot::TransparentWater),
            stock(PassSlot::TransparentWaterMask),
            stock(PassSlot::AfterWaterDepth),
            PassEntry::nth(PassSlot::Game(GamePlace::AfterTransparent), 0),
        ];
        for rotation in 0..authored.len() {
            let mut arranged = authored.to_vec();
            arranged.rotate_left(rotation);
            let mut passes: Vec<_> = arranged
                .iter()
                .map(|entry| PassDeclaration::nth(entry.slot(), entry.occurrence()))
                .collect();
            forward_order(&mut passes);
            assert_eq!(
                passes
                    .iter()
                    .map(PassDeclaration::entry)
                    .collect::<Vec<_>>(),
                expected,
                "rotated by {rotation}"
            );
        }
    }

    /// The place before post follows every other role, stock and game, whatever order the
    /// features contributed their passes in: nothing else in the frame writes the scene colour
    /// after it. Its passes keep occurrence order.
    #[test]
    fn the_place_before_post_follows_every_other_pass_of_the_frame() {
        use worldrunner_render_post::PassEntry;
        let before_post =
            |occurrence| PassEntry::nth(PassSlot::Game(GamePlace::BeforePost), occurrence);
        let mut authored: Vec<PassEntry> = every_role().into_iter().map(PassEntry::new).collect();
        authored.extend(
            [
                GamePlace::AfterDepthPrepass,
                GamePlace::BeforeOpaque,
                GamePlace::AfterOpaque,
                GamePlace::AfterOpaqueSnapshots,
                GamePlace::AfterTransparent,
            ]
            .map(|place| PassEntry::new(PassSlot::Game(place))),
        );
        let earlier = authored.len();
        authored.extend([before_post(1), before_post(0)]);
        for rotation in 0..authored.len() {
            let mut arranged = authored.clone();
            arranged.rotate_left(rotation);
            let mut passes: Vec<_> = arranged
                .iter()
                .map(|entry| PassDeclaration::nth(entry.slot(), entry.occurrence()))
                .collect();
            forward_order(&mut passes);
            let entries: Vec<_> = passes.iter().map(PassDeclaration::entry).collect();
            assert_eq!(
                entries[earlier..],
                [before_post(0), before_post(1)],
                "rotated by {rotation}"
            );
            assert_eq!(
                entries[earlier - 1],
                PassEntry::new(PassSlot::ScreenSpaceAfterTransparent),
                "rotated by {rotation}"
            );
        }
    }

    #[test]
    fn contours_follow_all_opaque_occurrences_before_the_snapshot() {
        use worldrunner_render_post::PassEntry;
        let mut passes = vec![
            PassDeclaration::new(PassSlot::AfterOpaqueSnapshot),
            PassDeclaration::nth(PassSlot::Opaque, 7),
            PassDeclaration::nth(PassSlot::ContourIds, 1),
            PassDeclaration::new(PassSlot::Opaque),
            PassDeclaration::new(PassSlot::ContourIds),
        ];
        forward_order(&mut passes);
        assert_eq!(
            passes
                .iter()
                .map(PassDeclaration::entry)
                .collect::<Vec<_>>(),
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
            passes: slots
                .into_iter()
                .map(worldrunner_render_post::FeaturePass::new)
                .collect(),
            effects: vec!["SSR"],
        }
    }

    #[test]
    fn stock_ssr_orders_early_without_moving_a_caller_late_reflection_trace() {
        use PassSlot::*;
        use worldrunner_render_post::PassEntry;
        let stock = PassEntry::new;
        let caller_trace = PassEntry::nth(ReflectionTrace, 7);
        let caller_mip = stock(ReflectionMip(2));
        let caller_resolve = PassEntry::nth(ReflectionResolve, 7);
        let caller_depth = PassEntry::nth(ReflectionDepthPyramid(0), 7);
        let late_producer = stock(Game(GamePlace::AfterTransparent));
        let late_depth = stock(AfterWaterDepth);
        let alpha = PassEntry::STOCK_MESH_ALPHA;
        let expected = [
            stock(Opaque),
            stock(BeforeAlphaDepth),
            stock(ReflectionDepthPyramid(0)),
            stock(ReflectionTrace),
            stock(ReflectionMip(1)),
            stock(ReflectionResolve),
            alpha,
            late_depth,
            late_producer,
            caller_depth,
            caller_trace,
            caller_mip,
            caller_resolve,
        ];
        let mut baked: Vec<_> = expected
            .iter()
            .rev()
            .map(|entry| PassDeclaration::nth(entry.slot(), entry.occurrence()))
            .collect();
        let reflection = reflection_declaration(expected[2..6].iter().map(|entry| entry.slot()));
        with_pre_alpha_reflections(&mut baked, Some(&reflection));
        assert_eq!(
            baked.iter().map(PassDeclaration::entry).collect::<Vec<_>>(),
            expected
        );
    }
}
