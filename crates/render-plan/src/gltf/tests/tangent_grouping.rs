use std::error::Error;

use serde_json::json;

use super::{
    hardening::edit_glb,
    stock_and_tangents::{textured, with_tangents},
    *,
};
use crate::SceneMesh;

const GENERATED_W_FACTOR: i64 = -1;
const UNIT: i64 = 1_000_000;
const QUAD_INDICES: &[u32] = &[0, 1, 2, 0, 2, 3];
const QUAD_POSITIONS: [[i64; 3]; 4] = [[0, 0, 0], [1000, 0, 0], [1000, 1000, 0], [0, 1000, 0]];
const FALLBACK: [i64; 4] = [0, UNIT, 0, UNIT];
const MAX_UV: u16 = u16::MAX;

struct MixedQuad {
    uv: [[u16; 2]; 4],
    indices: &'static [u32],
    splits: &'static [usize],
    main_frames: &'static [[i64; 4]],
}

const SHARED: MixedQuad = MixedQuad {
    uv: [[0, MAX_UV], [0, 0], [MAX_UV, 0], [0, MAX_UV]],
    indices: QUAD_INDICES,
    splits: &[],
    main_frames: &[FALLBACK; 4],
};

const SPLIT: MixedQuad = MixedQuad {
    uv: [[0, 0], [0, MAX_UV], [MAX_UV, MAX_UV], [0, 0]],
    indices: &[0, 1, 2, 4, 5, 3],
    splits: &[0, 2],
    main_frames: &[
        [0, UNIT, 0, -UNIT],
        [0, UNIT, 0, -UNIT],
        [0, UNIT, 0, -UNIT],
        FALLBACK,
        FALLBACK,
        FALLBACK,
    ],
};

const AVERAGED: MixedQuad = MixedQuad {
    // Shifting only the valid triangle's third V by 1/16 tilts its tangent
    // about 3.6 degrees from the fallback, within the five-degree grouping threshold.
    uv: [[0, MAX_UV], [0, 0], [MAX_UV, 4096], [0, MAX_UV]],
    indices: QUAD_INDICES,
    splits: &[],
    main_frames: &[
        [31_205, 999_513, 0, UNIT],
        [62_379, 998_053, 0, UNIT],
        [31_205, 999_513, 0, UNIT],
        FALLBACK,
    ],
};

#[test]
fn shared_collapsed_quad_at_load() {
    assert_load(&SHARED);
}

#[test]
fn shared_collapsed_quad_at_stock_regeneration() {
    assert_regeneration(&SHARED);
}

#[test]
fn split_collapsed_quad_at_load() {
    assert_load(&SPLIT);
}

#[test]
fn split_collapsed_quad_at_stock_regeneration() {
    assert_regeneration(&SPLIT);
}

#[test]
fn averaged_collapsed_quad_at_load() {
    assert_load(&AVERAGED);
}

#[test]
fn averaged_collapsed_quad_at_stock_regeneration() {
    assert_regeneration(&AVERAGED);
}

fn mixed_quad(case: &MixedQuad, set: u32) -> Vec<u8> {
    edit_glb(
        &textured(&json!({"normalTexture":{"index":0,"texCoord":set}})),
        |_, bin| {
            for (lane, value) in bin[96..112]
                .chunks_exact_mut(2)
                .zip(case.uv.into_iter().flatten())
            {
                lane.copy_from_slice(&value.to_le_bytes());
            }
        },
    )
}

fn options(space: GltfSpace, max_vertices: usize) -> GltfOptions {
    GltfOptions {
        space,
        limits: GltfLimits {
            max_vertices,
            ..GltfLimits::default()
        },
        ..GltfOptions::default()
    }
}

fn assert_load(case: &MixedQuad) {
    let bytes = mixed_quad(case, 0);
    let count = case.main_frames.len();
    for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
        let asset = load_glb(&bytes, options(space, GltfLimits::default().max_vertices)).unwrap();
        let (_, primitive, _) = asset.instances().next().unwrap();
        assert!(primitive.tangents_generated());
        assert_mixed_mesh(case, primitive.mesh(), space);

        let asset = load_glb(&bytes, options(space, count)).unwrap();
        assert_mixed_mesh(case, asset.instances().next().unwrap().1.mesh(), space);
        assert_vertex_limit(
            &load_glb(&bytes, options(space, count - 1)).unwrap_err(),
            count - 1,
        );
    }
}

fn stock_mesh(
    asset: &GltfAsset,
    set: u32,
    scale: [f32; 2],
) -> Result<SceneMesh, StockConversionError> {
    let (_, primitive, material) = asset.instances().next().unwrap();
    let mut material = material.clone();
    material.normal.as_mut().unwrap().transform = Some(GltfTextureTransform {
        tex_coord: Some(set),
        scale,
        ..GltfTextureTransform::default()
    });
    primitive
        .clone()
        .into_stock_with_losses(&material, asset.white_texture)
        .map(|(mesh, _, _)| mesh)
}

fn assert_regeneration(case: &MixedQuad) {
    // The untouched unit chart on UV1 loads without splitting. Remapping to UV0
    // at stock conversion tests regeneration and its budget from that unsplit mesh.
    let bytes = mixed_quad(case, 1);
    let count = case.main_frames.len();
    for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
        for limit in [GltfLimits::default().max_vertices, count] {
            let asset = load_glb(&bytes, options(space, limit)).unwrap();
            let source = &asset.instances().next().unwrap().1.mesh().lods()[0];
            assert_eq!(source.indices(), QUAD_INDICES);
            assert_eq!(source.vertices().len(), 4);
            let mesh = stock_mesh(&asset, 0, [2.0; 2]).unwrap();
            assert_mixed_mesh(case, &mesh, space);
        }
        let limit = count - 1;
        if limit < QUAD_POSITIONS.len() {
            assert_vertex_limit(&load_glb(&bytes, options(space, limit)).unwrap_err(), limit);
        } else {
            let asset = load_glb(&bytes, options(space, limit)).unwrap();
            let error = stock_mesh(&asset, 0, [2.0; 2]).unwrap_err();
            assert_eq!(error.slot, "normalTexture");
            assert_vertex_limit(error.source().unwrap().downcast_ref().unwrap(), limit);
        }
    }
}

fn assert_vertex_limit(error: &GltfError, limit: usize) {
    assert!(
        matches!(error, GltfError::Limit { resource: "vertices", limit: actual } if *actual == limit),
        "{error:?}"
    );
}

fn direction_in_space([x, y, z]: [i64; 3], space: GltfSpace) -> [i64; 3] {
    match space {
        GltfSpace::Authored => [x, y, z],
        GltfSpace::EngineScene => [x, -z, y],
    }
}

fn frame_in_space([x, y, z, w]: [i64; 4], space: GltfSpace, w_factor: i64) -> [i64; 4] {
    let [x, y, z] = direction_in_space([x, y, z], space);
    [x, y, z, w * w_factor]
}

fn assert_mixed_mesh(case: &MixedQuad, mesh: &SceneMesh, space: GltfSpace) {
    let lod = &mesh.lods()[0];
    let frames: Vec<_> = lod
        .vertices()
        .iter()
        .map(|v| v.tangent_micro.unwrap())
        .collect();
    eprintln!(
        "{space:?}: indices={:?} vertices={} tangent_micro={frames:?}",
        lod.indices(),
        lod.vertices().len()
    );
    assert_eq!(lod.indices(), case.indices, "{space:?} indices");
    assert_eq!(
        lod.vertices().len(),
        case.main_frames.len(),
        "{space:?} vertex count"
    );
    let positions: Vec<_> = lod
        .vertices()
        .iter()
        .map(|v| v.position_millimeters)
        .collect();
    let expected_positions: Vec<_> = (0..QUAD_POSITIONS.len())
        .chain(case.splits.iter().copied())
        .map(|i| direction_in_space(QUAD_POSITIONS[i], space))
        .collect();
    assert_eq!(positions, expected_positions, "{space:?} split sources");
    for &index in &lod.indices()[3..] {
        assert_eq!(
            frames[index as usize][3],
            UNIT * GENERATED_W_FACTOR,
            "{space:?} collapsed corner {index}"
        );
    }
    let expected: Vec<_> = case
        .main_frames
        .iter()
        .map(|&f| frame_in_space(f, space, GENERATED_W_FACTOR))
        .collect();
    assert_eq!(frames, expected, "{space:?} tangent frames");
}

fn slanted_quad() -> Vec<u8> {
    edit_glb(
        &textured(&json!({"normalTexture":{"index":0}})),
        |doc, bin| {
            let positions = [
                0.0_f32, 0.0, 0.0, 0.75, 1.0, 0.0, 0.75, 2.0, 0.0, 0.0, 1.0, 0.0,
            ];
            for (lane, value) in bin[..48].chunks_exact_mut(4).zip(positions) {
                lane.copy_from_slice(&value.to_le_bytes());
            }
            doc["accessors"][0]["max"] = json!([0.75, 2.0, 0.0]);
        },
    )
}

#[test]
fn off_axis_authored_and_generated_frames_agree_under_stock_mirrors() {
    let generated = slanted_quad();
    let authored = with_tangents(&generated, [0.6, 0.8, 0.0, -1.0]);
    for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
        let authored = load_glb(&authored, options(space, 4)).unwrap();
        let generated = load_glb(&generated, options(space, 4)).unwrap();
        for (scale, frame) in [
            ([-2.0, 3.0], [-600_000, -800_000, 0, UNIT]),
            ([2.0, -3.0], [600_000, 800_000, 0, UNIT]),
            ([-2.0, -3.0], [-600_000, -800_000, 0, -UNIT]),
        ] {
            let a = stock_mesh(&authored, 0, scale).unwrap();
            let g = stock_mesh(&generated, 0, scale).unwrap();
            let expected = frame_in_space(frame, space, 1);
            let generated_expected = frame_in_space(frame, space, -GENERATED_W_FACTOR);
            assert_stock_quad(&a, expected, space, scale, "authored");
            assert_stock_quad(&g, generated_expected, space, scale, "generated");
        }
    }
}

fn assert_stock_quad(
    mesh: &SceneMesh,
    expected: [i64; 4],
    space: GltfSpace,
    scale: [f32; 2],
    path: &str,
) {
    let lod = &mesh.lods()[0];
    let frames: Vec<_> = lod
        .vertices()
        .iter()
        .map(|v| v.tangent_micro.unwrap())
        .collect();
    eprintln!(
        "{space:?} {scale:?} {path}: indices={:?} vertices={} tangent_micro={frames:?}",
        lod.indices(),
        lod.vertices().len()
    );
    assert_eq!(lod.indices(), QUAD_INDICES);
    assert_eq!(lod.vertices().len(), 4);
    assert_eq!(frames, [expected; 4], "{space:?} {scale:?} {path}");
}
