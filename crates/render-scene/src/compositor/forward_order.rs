//! Orders prefix passes, stock passes, and declared game passes for one frame.
//!
//! The sequence is the stock stage and layer from `PassSlot::forward_position`, with game windows
//! at their graph positions:
//!
//! 1. shadow caster layers
//! 2. depth/normal prepass
//! 3. prefix passes after the prepass
//! 4. the stock deferred G-buffer
//! 5. prefix passes over the stock G-buffer
//! 6. depth pyramid levels
//! 7. occlusion metadata levels
//! 8. SSAO, horizontal blur, then final blur
//! 9. celestial radiance
//! 10. `FrameState::UnderOpaque` passes, then `GameProgram` and deferred lighting
//! 11. opaque
//! 12. `FrameState::OverOpaque` passes
//! 13. contour IDs, then opaque colour snapshot
//! 14. opaque depth snapshot
//! 15. `FrameState::OverSnapshots` passes
//! 16. transparent water, then its mask
//! 17. before-alpha depth, then reflection depth pyramid, trace, mips and resolve when scheduled
//! 18. transparent alpha, then post-water depth
//! 19. `FrameState::OverTransparency` passes
//! 20. reflection depth pyramid, trace and mips not scheduled before alpha
//! 21. reflection resolve and screen-space-after-transparent
//! 22. `FrameState::Final` passes
//!
//! Resource dependencies can move game passes within their declared windows. The graph preserves
//! listed order for a feature's touching passes and uses its topological tie-break otherwise.
use crate::compositor::order_memo::OrderMemo;
use crate::compositor::pass_plan::OpaqueRouting;
use std::collections::{BTreeMap, HashSet};
use worldrunner_render_post::AttachmentView;
use worldrunner_render_post::{
    FeatureDeclaration, FrameError, GameNode, GraphError, GraphInput, GraphPass, PassDeclaration,
    PassEntry, PassSlot, ResourceRef, StockNode,
};

pub(crate) const fn forward_position(slot: PassSlot) -> Option<(u8, u32)> {
    slot.forward_position()
}

fn early_entries(early: Option<&FeatureDeclaration>) -> Vec<PassEntry> {
    early
        .into_iter()
        .flat_map(|decl| &decl.passes)
        .map(worldrunner_render_post::FeaturePass::entry)
        .collect()
}

fn stock_key(pass: &PassDeclaration, early: &[PassEntry]) -> (Option<(u8, u32, u32)>, u32) {
    let entry = pass.entry();
    (
        pass.slot.forward_order(early.contains(&entry)),
        pass.occurrence,
    )
}

/// Orders a list that is not planned again each frame, as [`forward_order_remembered`] does.
///
/// # Errors
/// Those of [`forward_order_remembered`].
pub(crate) fn forward_order(
    passes: &mut [PassDeclaration],
    features: &[&FeatureDeclaration],
    views: &[AttachmentView],
    early: Option<&FeatureDeclaration>,
) -> Result<(), FrameError> {
    forward_order_remembered(passes, features, views, early, &mut OrderMemo::default())
}

/// Orders the supplied entries, with the order in `orders` if the graph already worked it out for
/// the same input, and leaves them unchanged when graph planning refuses.
///
/// # Errors
/// [`FrameError::DuplicatePass`] for a game pass listed twice,
/// [`FrameError::MissingProducer`] for a read that no pass of the frame writes and no kept contents
/// satisfy, [`FrameError::Graph`] for every other refusal of the ordering graph, and the
/// opaque-routing error when the scene Opaque pass is absent or ambiguous.
pub(crate) fn forward_order_remembered(
    passes: &mut [PassDeclaration],
    features: &[&FeatureDeclaration],
    views: &[AttachmentView],
    early: Option<&FeatureDeclaration>,
    orders: &mut OrderMemo,
) -> Result<(), FrameError> {
    reject_duplicate_game_ids(passes)?;
    let early = early_entries(early);
    if !passes
        .iter()
        .any(|pass| matches!(pass.slot, PassSlot::Game(_)))
    {
        passes.sort_by_key(|pass| stock_key(pass, &early));
        return Ok(());
    }
    let (color, depth) = frame_targets(passes)?;
    let stock = stock_nodes(passes, features, &early);
    let game = game_nodes(passes);
    let kept = views
        .iter()
        .filter(|view| view.retained() || view.prepared_contents())
        .map(AttachmentView::resource)
        .collect::<Vec<_>>();
    let ordered = orders
        .order(&GraphInput {
            stock: &stock,
            game: &game,
            color,
            depth,
            kept: &kept,
        })
        .map_err(planning_error)?;
    let rank: BTreeMap<_, _> = ordered
        .iter()
        .enumerate()
        .map(|(index, pass)| (*pass, index))
        .collect();
    passes.sort_by_key(|pass| match pass.slot {
        PassSlot::Game(id) => rank[&GraphPass::Game(id)],
        _ => rank[&GraphPass::Stock(pass.entry())],
    });
    Ok(())
}

fn reject_duplicate_game_ids(passes: &[PassDeclaration]) -> Result<(), FrameError> {
    let mut ids = HashSet::new();
    for pass in passes {
        if let PassSlot::Game(id) = pass.slot
            && !ids.insert(id)
        {
            return Err(FrameError::DuplicatePass(PassEntry::new(PassSlot::Game(
                id,
            ))));
        }
    }
    Ok(())
}

/// A read that nothing satisfies is the same error in a frame without game passes, where only
/// frame validation finds it.
fn planning_error(error: GraphError) -> FrameError {
    match error {
        GraphError::NoContents { resource, .. } => FrameError::MissingProducer(resource),
        error => FrameError::from(error),
    }
}

fn frame_targets(
    passes: &[PassDeclaration],
) -> Result<(Option<ResourceRef>, Option<ResourceRef>), FrameError> {
    if passes.iter().any(|pass| pass.slot == PassSlot::Opaque) {
        let pass = OpaqueRouting::new(passes, None).select()?.pass;
        return Ok((
            pass.color.as_ref().map(|color| color.resource),
            pass.depth.as_ref().map(|depth| depth.resource),
        ));
    }
    let depth = passes
        .iter()
        .find(|pass| pass.slot == PassSlot::DepthNormalPrepass)
        .and_then(|pass| pass.depth.as_ref())
        .map(|attachment| attachment.resource);
    Ok((None, depth))
}

fn stock_nodes(
    passes: &[PassDeclaration],
    features: &[&FeatureDeclaration],
    early: &[PassEntry],
) -> Vec<StockNode> {
    let mut stock: Vec<_> = passes
        .iter()
        .filter(|pass| !matches!(pass.slot, PassSlot::Game(_)))
        .collect();
    stock.sort_by_key(|pass| stock_key(pass, early));
    stock
        .into_iter()
        .map(|pass| {
            let entry = pass.entry();
            let mut reads = features
                .iter()
                .flat_map(|feature| &feature.passes)
                .filter(|feature| feature.entry() == entry)
                .flat_map(|feature| feature.reads.iter().copied())
                .collect::<Vec<_>>();
            if let Some(depth) = &pass.depth
                && depth.read_only
            {
                reads.push(depth.resource);
            }
            let writes = pass
                .written()
                .into_iter()
                .map(|(resource, _)| resource)
                .collect();
            StockNode {
                entry,
                pre_alpha_reflections: early.contains(&entry),
                reads,
                writes,
            }
        })
        .collect()
}

fn game_nodes(passes: &[PassDeclaration]) -> Vec<GameNode> {
    passes
        .iter()
        .filter_map(|pass| {
            let PassSlot::Game(id) = pass.slot else {
                return None;
            };
            let declaration = pass.game.as_ref();
            let mut reads = declaration.map_or_else(Vec::new, |game| game.reads.clone());
            if let Some(depth) = &pass.depth
                && depth.read_only
            {
                reads.push(depth.resource);
            }
            let writes = pass
                .written()
                .into_iter()
                .map(|(resource, _)| resource)
                .collect();
            Some(GameNode {
                id,
                prefix: declaration.is_some_and(|game| game.prefix),
                over_stock_gbuffer: declaration.is_some_and(|game| game.over_stock_gbuffer),
                state: declaration.and_then(|game| game.state),
                reads,
                writes,
                over: declaration.map_or_else(Vec::new, |game| game.over.clone()),
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "forward_order_tests.rs"]
mod tests;
