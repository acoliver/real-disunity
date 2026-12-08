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
            assert_stock_quad(&a, expected, space, scale, "authored");
            assert_stock_quad(&g, expected, space, scale, "generated");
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

const UNIT_CHART: [[u16; 2]; 3] = [[0, 0], [MAX_UV, 0], [0, MAX_UV]];
const SKEW_POSITIONS: [Vec3; 5] = [
    Vec3::ZERO,
    Vec3::X,
    Vec3::new(1.0, 0.01, 0.0),
    Vec3::new(1.0, 0.06, 0.0),
    Vec3::Y,
];
const SKEW_INDICES: [u16; 6] = [0, 1, 2, 0, 3, 4];

fn unit_chart_triangle(normal: Vec3, v_edge: Vec3, unreferenced: bool) -> Vec<u8> {
    let points = [Vec3::ZERO, Vec3::X, v_edge, Vec3::new(1.0, 1.0, 0.0)];
    let normals = [normal, Vec3::Z, Vec3::Z, Vec3::Z];
    let uv = [UNIT_CHART[0], UNIT_CHART[1], UNIT_CHART[2], [MAX_UV; 2]];
    let n = if unreferenced { 4 } else { 3 };
    indexed_normal_chart(&points[..n], &normals[..n], &uv[..n], &[0, 1, 2])
}

fn skew_chart() -> Vec<u8> {
    let [origin, u, v] = UNIT_CHART;
    indexed_normal_chart(
        &SKEW_POSITIONS,
        &[Vec3::Z; 5],
        &[origin, u, v, u, v],
        &SKEW_INDICES,
    )
}

fn indexed_normal_chart(
    positions: &[Vec3],
    normals: &[Vec3],
    uv: &[[u16; 2]],
    indices: &[u16],
) -> Vec<u8> {
    let base = textured(&json!({"normalTexture":{"index":0}}));
    edit_glb(&base, |doc, bin| {
        let mut append = |accessor: usize, count, data: Vec<u8>| {
            doc["bufferViews"][accessor]["byteOffset"] = json!(bin.len());
            doc["bufferViews"][accessor]["byteLength"] = json!(data.len());
            doc["accessors"][accessor]["count"] = json!(count);
            bin.extend(data);
        };
        let vectors = |values: &[Vec3]| {
            values
                .iter()
                .flat_map(|v| v.to_array())
                .flat_map(f32::to_le_bytes)
                .collect()
        };
        append(0, positions.len(), vectors(positions));
        append(1, normals.len(), vectors(normals));
        append(
            2,
            uv.len(),
            uv.iter().flatten().flat_map(|v| v.to_le_bytes()).collect(),
        );
        append(
            5,
            indices.len(),
            indices.iter().flat_map(|i| i.to_le_bytes()).collect(),
        );
        let bounds = |combine: fn(Vec3, Vec3) -> Vec3| {
            positions
                .iter()
                .copied()
                .reduce(combine)
                .unwrap()
                .to_array()
        };
        doc["accessors"][0]["min"] = json!(bounds(Vec3::min));
        doc["accessors"][0]["max"] = json!(bounds(Vec3::max));
        doc["meshes"][0]["primitives"][0]["attributes"] =
            json!({"POSITION":0,"NORMAL":1,"TEXCOORD_0":2});
        doc["buffers"][0]["byteLength"] = json!(bin.len());
    })
}

const TANGENT_X: [i64; 4] = [UNIT, 0, 0, UNIT];
const TRIANGLE_INDICES: &[u32] = &[0, 1, 2];

#[test]
fn unreferenced_vertex_gets_fallback_frame() {
    let source = unit_chart_triangle(Vec3::Z, Vec3::Y, true);
    assert_triangle_frames(&source, &[TANGENT_X, TANGENT_X, TANGENT_X, FALLBACK]);
}

#[test]
fn zero_handedness_dot_keeps_projected_tangent() {
    // At vertex 0, N and dP/dV are both +Y, so the dot is zero with T = +X.
    let source = unit_chart_triangle(Vec3::Y, Vec3::Y, false);
    assert_triangle_frames(&source, &[TANGENT_X; 3]);
}

#[test]
fn zero_projection_uses_fallback_direction_and_keeps_v_handedness() {
    // At vertex 0, N and dP/dU are both +X. With fallback T = +Y,
    // cross(N, T) = +Z has negative dot with dP/dV = (0, 1, -1).
    let source = unit_chart_triangle(Vec3::X, Vec3::new(0.0, 1.0, -1.0), false);
    assert_triangle_frames(&source, &[[0, UNIT, 0, -UNIT], TANGENT_X, TANGENT_X]);
}

#[test]
fn averaged_tangent_can_point_its_bitangent_toward_increasing_v() {
    let source = skew_chart();
    for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
        let asset = load_glb(&source, options(space, GltfLimits::default().max_vertices)).unwrap();
        let primitive = &asset.meshes()[0].primitives[0];
        assert!(primitive.tangents_generated());
        let mesh = primitive.mesh();
        let tilted = [998_205, 59_892, 0, UNIT];
        assert_chart_frames(
            mesh,
            &[0, 1, 2, 0, 3, 4],
            &[
                [998_240, 59_300, 0, UNIT],
                TANGENT_X,
                TANGENT_X,
                tilted,
                tilted,
            ],
            space,
        );
        let origin = &mesh.lods()[0].vertices()[0];
        let [x, y, z, w] = origin.tangent_micro.unwrap();
        let tangent = glam::I64Vec3::new(x, y, z).as_dvec3() / 1_000_000.0;
        let normal = glam::I64Vec3::from_array(origin.normal_micro).as_dvec3() / 1_000_000.0;
        let bitangent = normal.cross(tangent) * (w.to_f64().unwrap() / 1_000_000.0);
        // The unit charts make each triangle's second edge its dP/dV.
        let [first_v, second_v] = [2, 4].map(|i| {
            space
                .direction(SKEW_POSITIONS[i] - SKEW_POSITIONS[0])
                .as_dvec3()
        });
        // This pins the documented limit of the per-corner sign convention:
        // after averaging, the shared bitangent can point toward increasing V.
        assert!(bitangent.dot(first_v) > 0.0);
        assert!(bitangent.dot(second_v) < 0.0);
    }
}

fn assert_triangle_frames(source: &[u8], main_frames: &[[i64; 4]]) {
    for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
        let asset = load_glb(source, options(space, GltfLimits::default().max_vertices)).unwrap();
        let primitive = &asset.meshes()[0].primitives[0];
        assert!(primitive.tangents_generated());
        assert_chart_frames(primitive.mesh(), TRIANGLE_INDICES, main_frames, space);
    }
}

fn assert_chart_frames(
    mesh: &SceneMesh,
    indices: &[u32],
    main_frames: &[[i64; 4]],
    space: GltfSpace,
) {
    let lod = &mesh.lods()[0];
    assert_eq!(lod.indices(), indices, "{space:?} indices");
    assert_eq!(
        lod.vertices().len(),
        main_frames.len(),
        "{space:?} vertex count"
    );
    for (vertex, &frame) in lod.vertices().iter().zip(main_frames) {
        let expected = frame_in_space(frame, space, GENERATED_W_FACTOR);
        assert_eq!(vertex.tangent_micro, Some(expected), "{space:?} frame");
    }
}
