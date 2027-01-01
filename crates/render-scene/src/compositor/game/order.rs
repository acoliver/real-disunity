use crate::compositor::order_memo::OrderMemo;
use std::collections::BTreeSet;
use worldrunner_render_post::{
    AttachmentLoad, AttachmentView, FrameError, PassDeclaration, PassEntry, PassSlot,
};

/// Places the game's passes of a separately encoded depth prefix, the ones `passes` lists from
/// index `stock` on, in forward order immediately after the depth prepass and before the depth
/// levels that read it, then reconciles the loads of the whole prefix as a frame drawn whole
/// does. A later pass that writes what an earlier one wrote loads it, so the prefix's game
/// passes declare the same attachments as the frame that lists them as completed.
///
/// # Errors
/// [`FrameError::MissingPass`] naming the depth prepass when the game planned passes into a
/// prefix whose stock passes, before index `stock`, list none. `passes` is then left as it was.
pub(crate) fn place_after_prepass(
    passes: &mut [PassDeclaration],
    stock: usize,
    views: &[AttachmentView],
    orders: &mut OrderMemo,
) -> Result<(), FrameError> {
    if passes.len() == stock {
        return Ok(());
    }
    if !passes[..stock]
        .iter()
        .any(|pass| pass.slot == PassSlot::DepthNormalPrepass)
    {
        return Err(FrameError::MissingPass(PassEntry::new(
            PassSlot::DepthNormalPrepass,
        )));
    }
    crate::compositor::forward_order::forward_order_remembered(passes, &[], views, None, orders)?;
    reconcile_loads(passes);
    Ok(())
}

fn is_game(pass: &PassDeclaration) -> bool {
    matches!(pass.slot, PassSlot::Game(_))
}

/// Loads what an earlier pass left, where the authored plan would clear it.
///
/// A game pass that first writes the frame's colour or depth declares a clear, and cannot know
/// what the stock passes before it did. Once the list is ordered, a game pass loads an
/// attachment that any earlier pass wrote, and an Opaque entry loads one that a game pass wrote,
/// so the game's output survives to the stock draws. A frame with no game pass is left as it
/// was.
pub(crate) fn reconcile_loads(passes: &mut [PassDeclaration]) {
    if !passes.iter().any(is_game) {
        return;
    }
    let mut written = BTreeSet::new();
    let mut written_by_game = BTreeSet::new();
    for pass in passes {
        let game = is_game(pass);
        let stock_after_game = matches!(
            pass.slot,
            PassSlot::Opaque | PassSlot::DeferredGbuffer | PassSlot::DeferredLighting
        );
        let attachments = pass
            .color
            .iter_mut()
            .chain(&mut pass.additional_colors)
            .chain(&mut pass.depth);
        for attachment in attachments {
            let clears = matches!(
                attachment.load,
                AttachmentLoad::ClearColor(_) | AttachmentLoad::ClearDepth(_)
            );
            let kept = (game && written.contains(&attachment.resource))
                || (stock_after_game && written_by_game.contains(&attachment.resource));
            if clears && kept {
                attachment.load = AttachmentLoad::Load;
            }
            if !attachment.read_only {
                written.insert(attachment.resource);
                if game {
                    written_by_game.insert(attachment.resource);
                }
            }
        }
        // A compute pass leaves what it writes through storage images stored, as an attachment
        // that stores does, so a pass after it that attaches the subresource keeps it.
        for write in pass.storage_writes() {
            written.insert(write.resource);
            if game {
                written_by_game.insert(write.resource);
            }
        }
    }
}
