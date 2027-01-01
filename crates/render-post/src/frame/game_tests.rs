//! Game passes ordered among the stock snapshot passes, and the last ones before post.
use super::{reading, writing};
use crate::frame::validate_stock_order;
use crate::*;

use crate::game_pass_test_support::{declaration, game_slot};

#[test]
fn a_game_pass_after_the_opaque_snapshots_reads_what_the_snapshot_passes_wrote() {
    let color = writing(PassSlot::AfterOpaqueSnapshot, 0, "opaque snapshot color");
    let mut depth = writing(PassSlot::AfterOpaqueDepth, 0, "opaque snapshot depth");
    let mut device = depth.color.clone().unwrap();
    device.resource = ResourceRef::new("opaque snapshot device depth");
    depth.additional_colors.push(device.clone());
    let place = game_slot("over-snapshots", 0);
    let mut reader = declaration("over-snapshots", 0, FrameState::OverSnapshots);
    reader.color = writing(PassSlot::AfterOpaqueSnapshot, 0, "game output").color;
    let mut read = reading(PassEntry::new(place), "opaque snapshot color");
    read.passes[0].reads.push(device.resource);

    assert_eq!(
        validate_frame(
            &[color.clone(), depth.clone(), reader.clone()],
            std::slice::from_ref(&read),
            &[]
        ),
        Ok(())
    );
    assert_eq!(
        validate_frame(
            &[reader, color.clone(), depth.clone()],
            std::slice::from_ref(&read),
            &[]
        ),
        Err(FrameError::MissingProducer(color.color.unwrap().resource)),
        "a reader listed before the snapshot passes has no producer"
    );
    let mut reopened = writing(
        PassSlot::ScreenSpaceAfterTransparent,
        0,
        "opaque snapshot device depth",
    );
    reopened.color.as_mut().unwrap().load = AttachmentLoad::Load;
    assert_eq!(
        validate_frame(&[depth, reopened], &[], &[]),
        Err(FrameError::AttachmentHazard(device.resource)),
        "the device depth snapshot is written once per frame"
    );
}

/// A frozen plan lists the game's passes before post after every other colour writer, stock or
/// game: listed earlier, a later writer would draw over what they drew.
#[test]
fn a_frozen_plan_lists_the_games_passes_before_post_after_every_other_role() {
    let loading = |slot, occurrence| {
        let mut pass = writing(slot, occurrence, "scene color");
        pass.color.as_mut().unwrap().load = AttachmentLoad::Load;
        pass
    };
    let opaque = writing(PassSlot::Opaque, 0, "scene color");
    let mut transparent = declaration("over-transparency", 0, FrameState::OverTransparency);
    transparent.color = loading(PassSlot::Opaque, 0).color;
    let screen = loading(PassSlot::ScreenSpaceAfterTransparent, 0);
    let mut first = declaration("final-output", 0, FrameState::Final);
    first.color = loading(PassSlot::Opaque, 0).color;
    let mut second = declaration("final-output", 1, FrameState::Final);
    second.color = loading(PassSlot::Opaque, 0).color;

    let ordered = [
        opaque.clone(),
        transparent.clone(),
        screen.clone(),
        first.clone(),
        second.clone(),
    ];
    assert_eq!(validate_frame(&ordered, &[], &[]), Ok(()));
    assert_eq!(validate_stock_order(&ordered, &[]), Ok(()));

    for late in [&screen, &transparent] {
        let mut passes = vec![opaque.clone(), first.clone()];
        passes.push(late.clone());
        assert_eq!(
            validate_frame(&passes, &[], &[]),
            Ok(()),
            "resource validation alone accepts {}",
            late.entry()
        );
        assert_eq!(
            validate_stock_order(&passes, &[]),
            Err(FrameError::StockOrder {
                pass: PassEntry::new(game_slot("final-output", 0)),
                needs: late.entry(),
            }),
            "{} listed after the pass before post",
            late.entry()
        );
    }
    assert_eq!(
        validate_stock_order(&[opaque, second, first], &[]),
        Ok(()),
        "game pass IDs keep the order the plan lists them in"
    );
}

#[test]
fn declared_reflection_resolve_to_an_auxiliary_opaque_still_follows_every_opaque() {
    let auxiliary = writing(PassSlot::Opaque, 1, "auxiliary");
    let stock = writing(PassSlot::Opaque, 0, "scene color");
    let mut resolve = writing(PassSlot::ReflectionResolve, 0, "auxiliary");
    resolve.color.as_mut().unwrap().load = AttachmentLoad::Load;
    let mut passes = [auxiliary, resolve, stock];
    assert_eq!(validate_frame(&passes, &[], &[]), Ok(()));
    assert_eq!(
        validate_stock_order(&passes, &[]),
        Err(FrameError::StockOrder {
            pass: passes[1].entry(),
            needs: passes[2].entry(),
        })
    );
    passes.swap(1, 2);
    assert_eq!(validate_stock_order(&passes, &[]), Ok(()));
}

#[test]
fn a_non_scene_writer_after_final_is_admitted() {
    let opaque = writing(PassSlot::Opaque, 0, "scene color");
    let mut final_scene = declaration("final-output", 0, FrameState::Final);
    final_scene.color = writing(PassSlot::Opaque, 0, "scene color").color;
    let mut later_game = declaration("diagnostic-writer", 0, FrameState::OverTransparency);
    later_game.color = writing(PassSlot::Opaque, 0, "diagnostic output").color;
    assert_eq!(
        validate_stock_order(&[opaque, final_scene, later_game], &[]),
        Ok(())
    );
}
