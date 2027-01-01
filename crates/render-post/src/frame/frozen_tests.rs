//! CPU admission checks for contours against every opaque occurrence.
use super::*;
use crate::frame::validate_stock_order;

use crate::game_pass_test_support::{declaration, game_slot};

fn contour_plan(position: usize, prepass: bool) -> (Vec<PassDeclaration>, FeatureDeclaration) {
    let color = attachment(
        AttachmentLoad::ClearColor(wgpu::Color::TRANSPARENT),
        wgpu::StoreOp::Store,
    );
    let depth = AttachmentDeclaration {
        resource: ResourceRef::new("scene depth"),
        format: wgpu::TextureFormat::Depth32Float,
        load: AttachmentLoad::ClearDepth(1.0),
        ..color.clone()
    };
    let seed = if prepass {
        PassSlot::DepthNormalPrepass
    } else {
        PassSlot::Celestial
    };
    let mut first = PassDeclaration::new(seed);
    first.depth = Some(depth.clone());
    let mut passes = vec![first];
    for occurrence in [0, 7] {
        let mut opaque = PassDeclaration::nth(PassSlot::Opaque, occurrence);
        opaque.color = Some(AttachmentDeclaration {
            load: if occurrence == 0 {
                color.load
            } else {
                AttachmentLoad::Load
            },
            ..color.clone()
        });
        opaque.depth = Some(AttachmentDeclaration {
            load: AttachmentLoad::Load,
            ..depth.clone()
        });
        passes.push(opaque);
    }
    let mut contour = PassDeclaration::nth(PassSlot::ContourIds, 1);
    contour.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new("visible contour IDs"),
        format: wgpu::TextureFormat::R8Uint,
        ..color
    });
    contour.depth = Some(AttachmentDeclaration {
        load: AttachmentLoad::Load,
        read_only: true,
        ..depth
    });
    passes.insert(position, contour);
    let declaration = contour_declaration(&passes);
    (passes, declaration)
}

fn contour_declaration(passes: &[PassDeclaration]) -> FeatureDeclaration {
    FeatureDeclaration {
        passes: passes
            .iter()
            .map(|pass| {
                let mut feature = FeaturePass::nth(pass.slot, pass.occurrence);
                feature.color_format = pass.color.as_ref().map(|color| color.format);
                feature.depth_format = pass.depth.as_ref().map(|depth| depth.format);
                feature
            })
            .collect(),
        effects: vec![],
    }
}

fn contour_order(position: usize, prepass: bool) -> Result<(), FrameError> {
    let (passes, declaration) = contour_plan(position, prepass);
    let features = [declaration];
    assert_eq!(validate_frame(&passes, &features, &[]), Ok(()));
    validate_stock_order(&passes, &features)
}

#[test]
fn frozen_contour_before_all_opaque_entries_is_refused() {
    for prepass in [false, true] {
        assert_eq!(
            contour_order(1, prepass),
            Err(FrameError::StockOrder {
                pass: PassEntry::nth(PassSlot::ContourIds, 1),
                needs: PassEntry::new(PassSlot::Opaque),
            })
        );
    }
}

#[test]
fn frozen_contour_between_opaque_entries_is_refused() {
    for prepass in [false, true] {
        assert_eq!(
            contour_order(2, prepass),
            Err(FrameError::StockOrder {
                pass: PassEntry::nth(PassSlot::ContourIds, 1),
                needs: PassEntry::nth(PassSlot::Opaque, 7),
            })
        );
    }
}

#[test]
fn frozen_contour_after_all_opaque_entries_is_admitted() {
    for prepass in [false, true] {
        assert_eq!(contour_order(3, prepass), Ok(()));
    }
}

#[test]
fn frozen_alpha_roles_allow_either_order_for_paired_roles() {
    for (first, second) in [
        (PassSlot::BeforeAlphaDepth, PassSlot::TransparentAlpha),
        (PassSlot::ReflectionResolve, PassSlot::TransparentAlpha),
        (PassSlot::TransparentAlpha, PassSlot::AfterWaterDepth),
    ] {
        for occurrence in [0, PassEntry::STOCK_MESH_ALPHA.occurrence()] {
            let mut passes = [first, second].map(|slot| {
                let occurrence = if slot == PassSlot::TransparentAlpha {
                    occurrence
                } else {
                    0
                };
                PassDeclaration::nth(slot, occurrence)
            });
            assert_eq!(validate_stock_order(&passes, &[]), Ok(()));
            passes.swap(0, 1);
            assert_eq!(validate_stock_order(&passes, &[]), Ok(()));
        }
    }
}

fn alpha_plan() -> Vec<PassDeclaration> {
    let (mut passes, _) = contour_plan(3, true);
    let mask = passes.pop().unwrap().color.unwrap();
    let mut color = passes[2].color.clone().unwrap();
    color.load = AttachmentLoad::Load;
    let depth = passes[2].depth.clone().unwrap();
    let mut water = PassDeclaration::new(PassSlot::TransparentWater);
    water.color = Some(color.clone());
    water.depth = Some(depth.clone());
    let mut water_mask = PassDeclaration::new(PassSlot::TransparentWaterMask);
    water_mask.color = Some(mask);
    let mut snapshot = PassDeclaration::new(PassSlot::BeforeAlphaDepth);
    snapshot.depth = Some(AttachmentDeclaration {
        resource: ResourceRef::new("before alpha depth"),
        load: AttachmentLoad::ClearDepth(1.0),
        ..depth.clone()
    });
    let mut resolve = PassDeclaration::new(PassSlot::ReflectionResolve);
    resolve.color = Some(color.clone());
    let stock = PassEntry::STOCK_MESH_ALPHA;
    let mut alpha = PassDeclaration::nth(stock.slot(), stock.occurrence());
    alpha.color = Some(color);
    alpha.depth = Some(depth);
    passes.extend([water, water_mask, snapshot, resolve, alpha]);
    passes
}

fn alpha_declaration(passes: &[PassDeclaration]) -> FeatureDeclaration {
    let mut feature = contour_declaration(passes);
    for pass in &mut feature.passes {
        let resource = match pass.slot {
            PassSlot::BeforeAlphaDepth | PassSlot::TransparentWaterMask => "scene depth",
            PassSlot::ReflectionResolve if pass.occurrence == 0 => "before alpha depth",
            PassSlot::ReflectionResolve
            | PassSlot::ReflectionMip(_)
            | PassSlot::ScreenSpaceAfterTransparent => crate::REFLECTION_RADIANCE,
            PassSlot::Game(id) if id.pass == "over-transparency" => crate::REFLECTION_RADIANCE,
            _ => continue,
        };
        pass.reads.push(ResourceRef::new(resource));
    }
    feature
}

fn alpha_order(passes: &[PassDeclaration]) -> Result<(), FrameError> {
    let features = [alpha_declaration(passes)];
    assert_eq!(validate_frame(passes, &features, &[]), Ok(()));
    validate_stock_order(passes, &features)
}

#[test]
fn frozen_stock_alpha_allows_opaque_and_water_after_snapshot() {
    assert_eq!(alpha_order(&alpha_plan()), Ok(()));
    // Opaque may move past the snapshot, as long as it stays before the scene-color resolve.
    for (writer, destination) in [(2, 5), (3, 5), (3, 7), (4, 5), (4, 7)] {
        let mut passes = alpha_plan();
        let moved = passes.remove(writer);
        passes.insert(destination, moved);
        assert_eq!(alpha_order(&passes), Ok(()));
    }
}

fn reflection_trace(color: &AttachmentDeclaration) -> PassDeclaration {
    let mut trace = PassDeclaration::new(PassSlot::ReflectionTrace);
    trace.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new(crate::REFLECTION_RADIANCE),
        load: AttachmentLoad::ClearColor(wgpu::Color::TRANSPARENT),
        ..color.clone()
    });
    trace
}

#[test]
fn frozen_stock_alpha_disallows_the_late_reflection_resolve() {
    let mut passes = alpha_plan();
    let mut late = passes.remove(6);
    let trace = reflection_trace(late.color.as_ref().unwrap());
    passes.insert(6, trace);
    late.slot = PassSlot::ScreenSpaceAfterTransparent;
    passes.push(late);
    let error = Err(FrameError::UnsupportedEffect(
        "late reflection resolve with stock mesh alpha",
    ));
    assert_eq!(alpha_order(&passes), error);
    let late = passes.pop().unwrap();
    passes.insert(7, late);
    assert_eq!(alpha_order(&passes), Ok(()));
    passes[8].occurrence = 0;
    assert_eq!(alpha_order(&passes), Ok(()));
}

#[test]
fn frozen_stock_alpha_disallows_late_storage_composition() {
    let mut passes = alpha_plan();
    let color = passes[6].color.as_ref().unwrap();
    let trace = reflection_trace(color);
    let write = crate::StorageWrite::new(color.resource, color.format, color.size);
    let compose =
        PassDeclaration::compute_pass(PassSlot::ScreenSpaceAfterTransparent, 0, vec![write]);
    passes.insert(6, trace);
    passes.push(compose);
    assert_eq!(
        alpha_order(&passes),
        Err(FrameError::UnsupportedEffect(
            "late reflection resolve with stock mesh alpha"
        ))
    );
}

#[test]
fn frozen_stock_alpha_disallows_late_game_raster_composition() {
    let mut passes = alpha_plan();
    let mut compose = passes.remove(6);
    let trace = reflection_trace(compose.color.as_ref().unwrap());
    passes.insert(6, trace);
    compose.slot = game_slot("over-transparency", 0);
    compose.game = Some(crate::GameOrder {
        state: Some(crate::FrameState::OverTransparency),
        ..crate::GameOrder::default()
    });
    passes.push(compose);
    assert_late_composition_refused(&passes);
}

#[test]
fn frozen_stock_alpha_disallows_late_game_storage_composition() {
    let mut passes = alpha_plan();
    let color = passes[6].color.as_ref().unwrap();
    let trace = reflection_trace(color);
    let write = crate::StorageWrite::new(color.resource, color.format, color.size);
    let slot = game_slot("over-transparency", 0);
    let mut compose = PassDeclaration::compute_pass(slot, 0, vec![write]);
    compose.game.as_mut().unwrap().state = Some(FrameState::OverTransparency);
    passes.insert(6, trace);
    passes.push(compose);
    assert_late_composition_refused(&passes);
}

#[test]
fn frozen_stock_alpha_uses_its_own_scene_color() {
    let mut passes = alpha_plan();
    let mut compose = passes.remove(6);
    let trace = reflection_trace(compose.color.as_ref().unwrap());
    let first = passes[1].color.as_mut().unwrap();
    first.resource = ResourceRef::new("other opaque color");
    passes[2].color.as_mut().unwrap().load = first.load;
    compose.slot = PassSlot::ScreenSpaceAfterTransparent;
    passes.insert(6, trace);
    passes.push(compose);
    assert_late_composition_refused(&passes);
}

fn assert_late_composition_refused(passes: &[PassDeclaration]) {
    assert_eq!(
        alpha_order(passes),
        Err(FrameError::UnsupportedEffect(
            "late reflection resolve with stock mesh alpha"
        ))
    );
}

#[test]
fn frozen_stock_alpha_allows_caller_reading_radiance() {
    let mut passes = alpha_plan();
    let trace = reflection_trace(passes[6].color.as_ref().unwrap());
    let mut caller = PassDeclaration::nth(PassSlot::ScreenSpaceAfterTransparent, 1);
    caller.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new("caller's colour"),
        ..trace.color.clone().unwrap()
    });
    passes.insert(6, trace);
    passes.push(caller);
    assert_eq!(alpha_order(&passes), Ok(()));
}

#[test]
fn frozen_stock_alpha_allows_caller_depth_writes_on_either_side_of_snapshot() {
    let mut passes = alpha_plan();
    let depth = passes[2].depth.clone().unwrap();
    let mut writer = declaration("over-snapshots", 0, FrameState::OverSnapshots);
    writer.depth = Some(depth);
    passes.insert(4, writer);
    assert_eq!(alpha_order(&passes), Ok(()));
    let writer = passes.remove(4);
    passes.insert(6, writer);
    assert_eq!(alpha_order(&passes), Ok(()));
}

#[test]
fn frozen_stock_alpha_allows_late_reflection_mips_except_same_target_composition() {
    let mut passes = alpha_plan();
    let trace = reflection_trace(passes[6].color.as_ref().unwrap());
    let mut diagnostic = PassDeclaration::nth(PassSlot::ReflectionMip(1), 1);
    diagnostic.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new("diagnostic radiance"),
        ..trace.color.clone().unwrap()
    });
    passes.insert(6, trace);
    passes.push(diagnostic);
    assert_eq!(alpha_order(&passes), Ok(()));

    passes.last_mut().unwrap().color = passes[7].color.clone();
    assert_late_composition_refused(&passes);

    let diagnostic = passes.last_mut().unwrap();
    let color = diagnostic.color.as_mut().unwrap();
    let later_mip = ResourceRef {
        mip: 1,
        ..ResourceRef::new(crate::REFLECTION_RADIANCE)
    };
    color.resource = later_mip;
    color.load = AttachmentLoad::ClearColor(wgpu::Color::TRANSPARENT);
    let mut feature = alpha_declaration(&passes);
    let resolve = feature
        .passes
        .iter_mut()
        .find(|pass| pass.slot == PassSlot::ReflectionResolve)
        .unwrap();
    resolve.reads.push(later_mip);
    assert_eq!(validate_stock_order(&passes, &[feature]), Ok(()));
}

#[test]
fn frozen_stock_alpha_leaves_resolve_producer_validation_to_frame_checks() {
    let mut passes = alpha_plan();
    let trace = reflection_trace(passes[6].color.as_ref().unwrap());
    passes.push(trace);
    let mut feature = contour_declaration(&passes);
    feature.passes[6]
        .reads
        .push(ResourceRef::new(crate::REFLECTION_RADIANCE));
    let features = [feature];
    assert_eq!(
        validate_frame(&passes, &features, &[]),
        Err(FrameError::MissingProducer(ResourceRef::new(
            crate::REFLECTION_RADIANCE
        ))),
    );
    assert_eq!(validate_stock_order(&passes, &features), Ok(()));
    let trace = passes.pop().unwrap();
    passes.insert(6, trace);
    assert_eq!(validate_frame(&passes, &features, &[]), Ok(()));
    assert_eq!(validate_stock_order(&passes, &features), Ok(()));
}

#[test]
fn frozen_stock_alpha_allows_later_reflection_resolve_for_diagnostics() {
    let mut passes = alpha_plan();
    let trace = reflection_trace(passes[6].color.as_ref().unwrap());
    let mut diagnostic = PassDeclaration::nth(PassSlot::ReflectionResolve, 1);
    diagnostic.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new("diagnostic radiance"),
        ..trace.color.clone().unwrap()
    });
    passes.insert(6, trace);
    passes.push(diagnostic);
    assert_eq!(alpha_order(&passes), Ok(()));

    passes.last_mut().unwrap().color = passes[7].color.clone();
    assert_late_composition_refused(&passes);
}

#[test]
fn frozen_stock_alpha_allows_later_caller_alpha() {
    let mut passes = alpha_plan();
    let mut caller = PassDeclaration::new(PassSlot::TransparentAlpha);
    caller.color = passes.last().unwrap().color.clone();
    passes.push(caller);
    assert_eq!(alpha_order(&passes), Ok(()));
}

#[test]
fn frozen_stock_alpha_allows_later_caller_depth_writer_with_water_reflections() {
    let mut passes = alpha_plan();
    let trace = reflection_trace(passes[6].color.as_ref().unwrap());
    passes.insert(6, trace);
    let mut writer = declaration("over-snapshots", 0, FrameState::OverSnapshots);
    writer.depth = passes.last().unwrap().depth.clone();
    passes.push(writer);
    let mut feature = alpha_declaration(&passes);
    feature.passes[6]
        .reads
        .push(passes[4].color.as_ref().unwrap().resource);
    feature.passes[7]
        .reads
        .push(ResourceRef::new(crate::REFLECTION_RADIANCE));
    let features = [feature];
    assert_eq!(validate_frame(&passes, &features, &[]), Ok(()));
    assert_eq!(validate_stock_order(&passes, &features), Ok(()));
}
