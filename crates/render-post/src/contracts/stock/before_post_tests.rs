//! Final colour writes, resolved to physical subresources without a device.
use super::*;
use crate::{AttachmentDeclaration, AttachmentLoad, ComputeDeclaration, StorageWrite};
use wgpu::TextureAspect::All;

const COLOR: ResourceRef = ResourceRef::new("lit colour");
const AUX: ResourceRef = ResourceRef::new("auxiliary");
const KEY: AllocationKey = AllocationKey {
    id: 2,
    generation: 1,
};
const OTHER: AllocationKey = AllocationKey {
    id: 3,
    generation: 1,
};
const CELL: TextureRange = TextureRange::single(0, 0, All);
const PROGRAM: PassEntry = PassEntry::nth(PassSlot::GameProgram, 9);
const FINAL: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::BeforePost), 2);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn raster(entry: PassEntry, resource: ResourceRef) -> PassDeclaration {
    let mut pass = PassDeclaration::nth(entry.slot(), entry.occurrence());
    pass.color = Some(AttachmentDeclaration {
        resource,
        format: FORMAT,
        size: [4, 4],
        samples: 1,
        read_only: false,
        load: AttachmentLoad::Load,
        store: wgpu::StoreOp::Store,
    });
    pass
}

fn resolve(passes: &[PassDeclaration]) -> NativeBeforePost {
    NativeBeforePost::resolve(passes, |resource| {
        Ok(if resource.name == AUX.name {
            OTHER
        } else {
            KEY
        })
    })
    .unwrap()
}

fn assert_protected(passes: &[PassDeclaration]) {
    let order = resolve(passes);
    order.check(passes.len() - 1, PROGRAM, KEY, &CELL).unwrap();
    assert!(matches!(
        order.check(passes.len(), PROGRAM, KEY, &CELL),
        Err(FrameError::StockOrder {
            pass: FINAL,
            needs: PROGRAM
        })
    ));
}

#[test]
fn the_finished_colour_rejects_only_later_overlapping_writes() {
    let passes = [
        raster(PassEntry::new(PassSlot::Opaque), COLOR),
        raster(FINAL, COLOR),
    ];
    let order = resolve(&passes);
    order.check(2, PROGRAM, OTHER, &CELL).unwrap();
    order
        .check(2, PROGRAM, KEY, &TextureRange::single(1, 0, All))
        .unwrap();
    order
        .check(2, PROGRAM, KEY, &TextureRange::single(0, 1, All))
        .unwrap();
    assert_protected(&passes);
}

#[test]
fn stock_alpha_selects_the_scene_colour_among_multiple_outputs() {
    let mut last = raster(FINAL, AUX);
    last.additional_colors
        .push(raster(FINAL, COLOR).color.unwrap());
    let passes = [
        raster(PassEntry::new(PassSlot::Opaque), AUX),
        raster(PassEntry::STOCK_MESH_ALPHA, COLOR),
        last,
    ];
    resolve(&passes).check(3, PROGRAM, OTHER, &CELL).unwrap();
    assert_protected(&passes);
}

#[test]
fn a_storage_output_can_finish_the_scene_colour_under_another_name() {
    let mut last = PassDeclaration::nth(FINAL.slot(), FINAL.occurrence());
    last.compute = Some(ComputeDeclaration {
        writes: vec![StorageWrite::new(ResourceRef::new("alias"), FORMAT, [4, 4])],
    });
    assert_protected(&[raster(PassEntry::new(PassSlot::Opaque), COLOR), last]);
}

#[test]
fn independent_before_post_output_does_not_protect_scene_colour() {
    let passes = [
        raster(PassEntry::new(PassSlot::Opaque), COLOR),
        raster(FINAL, AUX),
    ];
    let order = resolve(&passes);
    order.check(2, PROGRAM, KEY, &CELL).unwrap();
    order.check(2, PROGRAM, OTHER, &CELL).unwrap();
}

#[test]
fn native_writes_after_multiple_outputs_protect_only_the_stock_colour() {
    let stock = raster(PassEntry::new(PassSlot::Opaque), COLOR);
    let auxiliary = raster(PassEntry::nth(PassSlot::Opaque, 1), AUX);
    let mut last = raster(FINAL, AUX);
    last.additional_colors.push(stock.color.clone().unwrap());
    let mut passes = [auxiliary, stock, last];
    for _ in 0..2 {
        assert_protected(&passes);
        resolve(&passes).check(3, PROGRAM, OTHER, &CELL).unwrap();
        passes.swap(0, 1);
    }
}

#[test]
fn an_auxiliary_only_finish_matters_only_when_it_aliases_the_scene() {
    let mut passes = [
        raster(PassEntry::nth(PassSlot::Opaque, 1), AUX),
        raster(PassEntry::new(PassSlot::Opaque), COLOR),
        raster(FINAL, AUX),
    ];
    let order = resolve(&passes);
    order.check(3, PROGRAM, KEY, &CELL).unwrap();
    order.check(3, PROGRAM, OTHER, &CELL).unwrap();
    passes[2] = raster(FINAL, ResourceRef::new("scene alias"));
    assert_protected(&passes);
}

#[test]
fn a_lone_custom_opaque_still_identifies_the_scene_colour() {
    assert_protected(&[
        raster(PassEntry::nth(PassSlot::Opaque, 7), COLOR),
        raster(FINAL, COLOR),
    ]);
}

#[test]
fn depth_only_stock_opaque_does_not_promote_an_auxiliary_colour() {
    let mut stock = PassDeclaration::new(PassSlot::Opaque);
    stock.depth = Some(AttachmentDeclaration {
        resource: ResourceRef::new("depth"),
        format: wgpu::TextureFormat::Depth32Float,
        size: [4, 4],
        samples: 1,
        read_only: false,
        load: AttachmentLoad::ClearDepth(1.0),
        store: wgpu::StoreOp::Store,
    });
    let passes = [
        raster(PassEntry::nth(PassSlot::Opaque, 1), AUX),
        stock,
        raster(FINAL, AUX),
    ];
    resolve(&passes).check(3, PROGRAM, OTHER, &CELL).unwrap();
}
