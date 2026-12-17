//! Golden digest test for the stock render artefacts.
//!
//! Pins the exact bytes of stock artefacts as they are today: the
//! `VertexLayoutSpec` Debug forms from `object::layout::vertex_layout`, the
//! `geometry::pack_vertices` and `skinning::pack_skinned_vertices` bytes of a
//! fixed mesh, and, for a handful of stock materials, the
//! `pipeline::MaterialUniform::to_bytes` output and the `PipelineKey` Debug
//! form. Each artefact becomes one line `<name> <sha256 lowercase hex>` in
//! `src/stock_digest.expected`; the test recomputes every line and fails
//! naming each artefact that differs.
//!
//! To re-record after an intentional change, run with
//! `RENDER_SCENE_UPDATE_DIGEST=1`; the test then rewrites the expectation file
//! and passes. Artefacts appear in a fixed source order.

use std::path::PathBuf;

use sha2::{Digest, Sha256};
use worldrunner_render_plan::{
    BillboardPolicy, SceneAlphaMode, SceneBlend, SceneBlendKind, SceneEmissionColor, SceneMaterial,
    SceneMaterialParts, SceneMeshLod, SceneSkinInfluence, SkeletonHandle, TextureHandle,
};

use crate::{
    geometry::pack_vertices,
    object::layout::{GeometryLayout, vertex_layout},
    pipeline::{MaterialUniform, PipelineKey},
    skinning::pack_skinned_vertices,
};

/// Environment variable that rewrites the expectation file instead of checking it.
const UPDATE_ENV: &str = "RENDER_SCENE_UPDATE_DIGEST";

/// Micro-units in one whole unit, matching the scene domain's scale.
const MICRO: i64 = 1_000_000;

/// Builds the fixed triangle the packer digests are made from. Every packed field carries a
/// distinct value (position, normal, texcoord, tangent, vertex occlusion and, through
/// `billboard`, the mode word), so a change to any field's encoding shows in the digest.
fn fixed_lod(billboard: Option<BillboardPolicy>) -> SceneMeshLod {
    let vertex = |position: [i64; 3], texcoord: [i64; 2]| worldrunner_render_plan::SceneVertex {
        tangent_micro: Some([MICRO, 0, 0, -MICRO]),
        position_millimeters: position,
        normal_micro: [0, 0, MICRO],
        texcoord_micro: texcoord,
    };
    SceneMeshLod::new(
        0,
        vec![
            vertex([0, 0, 0], [0, 0]),
            vertex([1_250, -40, 7], [750_000, 125_000]),
            vertex([-30, 980, 15], [62_500, 1_500_000]),
        ],
        vec![0, 1, 2],
        billboard,
    )
    .expect("the fixed triangle is a valid level")
    .with_vertex_occlusion(vec![1_000_000, 437_500, 0])
    .expect("one occlusion value per vertex")
}

/// Builds the fixed skinned version of the same mesh: a single joint, a split pair, and the
/// explicit zero row the scene domain admits.
fn fixed_skinned_lod() -> SceneMeshLod {
    fixed_lod(None)
        .with_skin_influences(
            SkeletonHandle::from_raw(0),
            vec![
                SceneSkinInfluence {
                    joints: [0, 0, 0, 0],
                    weights: [255, 0, 0, 0],
                },
                SceneSkinInfluence {
                    joints: [1, 2, 0, 0],
                    weights: [128, 127, 0, 0],
                },
                SceneSkinInfluence {
                    joints: [0, 0, 0, 0],
                    weights: [0, 0, 0, 0],
                },
            ],
        )
        .expect("each influence row sums to 255 or 0")
}

/// Builds a stock material with one optional texture slot present.
fn textured_material(slot: impl Fn(&mut SceneMaterialParts)) -> SceneMaterial {
    let mut parts = SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 1_000_000,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    };
    slot(&mut parts);
    SceneMaterial::new(parts).expect("the fixture material carries in-range scalars")
}

fn stock_material() -> SceneMaterial {
    textured_material(|_| {})
}

/// Every artefact in its fixed order, as (name, bytes or text to digest).
fn artefacts() -> Vec<(String, Vec<u8>)> {
    let mut artefacts = Vec::new();

    // 1. The vertex layouts the object path declares, in source order. The
    //    layout has no byte form, so its Debug formatting is digested.
    for (previous, geometry) in [
        (false, GeometryLayout::Static),
        (true, GeometryLayout::Static),
        (false, GeometryLayout::Skinned),
    ] {
        let name = format!(
            "vertex_layout_prev{previous}_{}",
            match geometry {
                GeometryLayout::Static => "static",
                GeometryLayout::Skinned => "skinned",
            }
        );
        artefacts.push((
            name,
            format!("{:?}", vertex_layout(previous, geometry)).into_bytes(),
        ));
    }

    // 2. The packed bytes of the fixed mesh, static and skinned.
    let packed = pack_vertices(&fixed_lod(None)).expect("the fixed mesh packs");
    artefacts.push(("pack_vertices_static".to_string(), packed));
    // CrossQuads packs the fixed mode, like no policy; these two change the mode word.
    for (name, policy) in [
        ("pack_vertices_yaw_locked", BillboardPolicy::YawLocked),
        ("pack_vertices_spherical", BillboardPolicy::Spherical),
    ] {
        let bytes =
            pack_vertices(&fixed_lod(Some(policy))).expect("the fixed billboard mesh packs");
        artefacts.push((name.to_string(), bytes));
    }
    let skinned = pack_skinned_vertices(&fixed_skinned_lod())
        .expect("the fixed mesh packs")
        .expect("the fixed level is skinned");
    artefacts.push(("pack_vertices_skinned".to_string(), skinned));

    // 3. Each stock material variant: its uniform bytes and its pipeline key. Alpha
    //    blending and double-sided culling live only in the key, emission only in the
    //    uniform, so both are pinned for every variant.
    let materials: [(&str, SceneMaterial); 9] = [
        ("material_default", stock_material()),
        (
            "material_normal",
            textured_material(|parts| parts.normal = Some(TextureHandle::from_raw(1))),
        ),
        (
            "material_rough_metal",
            textured_material(|parts| parts.roughness_metallic = Some(TextureHandle::from_raw(2))),
        ),
        (
            "material_ambient_occlusion",
            textured_material(|parts| parts.ambient_occlusion = Some(TextureHandle::from_raw(3))),
        ),
        (
            "material_self_illumination",
            textured_material(|parts| parts.self_illumination = Some(TextureHandle::from_raw(4))),
        ),
        (
            "material_masked",
            textured_material(|parts| {
                parts.alpha_mode = SceneAlphaMode::Mask {
                    cutoff_micro: 501_961,
                }
            }),
        ),
        (
            "material_blended",
            textured_material(|parts| {
                parts.alpha_mode = SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight));
            }),
        ),
        (
            "material_double_sided",
            textured_material(|parts| parts.double_sided = true),
        ),
        (
            "material_emission",
            stock_material().with_emission_color(
                SceneEmissionColor::new([12_000_000, 240_000, 48_000_000])
                    .expect("the fixture emission is in range"),
            ),
        ),
    ];
    for (name, material) in materials {
        artefacts.push((
            format!("{name}_uniform"),
            MaterialUniform::from_material(&material)
                .to_bytes()
                .to_vec(),
        ));
        artefacts.push((
            format!("{name}_pipeline_key"),
            format!("{:?}", PipelineKey::from_material(&material)).into_bytes(),
        ));
    }

    artefacts
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Path of the expectation file, next to this source file.
fn expectation_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("stock_digest.expected")
}

#[test]
fn stock_artefact_digests_match_the_expectation_file() {
    let lines: Vec<String> = artefacts()
        .into_iter()
        .map(|(name, bytes)| format!("{name} {}", digest(&bytes)))
        .collect();

    let path = expectation_path();
    if std::env::var(UPDATE_ENV).is_ok() {
        std::fs::write(&path, lines.join("\n") + "\n")
            .expect("the expectation file is writable next to the source");
        return;
    }

    let recorded = std::fs::read_to_string(&path)
        .expect("run with RENDER_SCENE_UPDATE_DIGEST=1 to record the expectation file");
    let expected: Vec<&str> = recorded.lines().filter(|line| !line.is_empty()).collect();

    let mut mismatches = Vec::new();
    for (index, actual) in lines.iter().enumerate() {
        match expected.get(index) {
            Some(recorded_line) if recorded_line == actual => {}
            Some(recorded_line) => mismatches.push(format!(
                "{actual}\n  differs from recorded\n  {recorded_line}"
            )),
            None => mismatches.push(format!("{actual}\n  has no recorded counterpart")),
        }
    }
    if expected.len() > lines.len() {
        mismatches.push(format!(
            "the expectation file carries {} artefact(s) the source no longer produces",
            expected.len() - lines.len()
        ));
    }

    assert!(
        mismatches.is_empty(),
        "stock artefact digests differ; re-record with {UPDATE_ENV}=1 after reviewing the change:\n{}",
        mismatches.join("\n")
    );
}
