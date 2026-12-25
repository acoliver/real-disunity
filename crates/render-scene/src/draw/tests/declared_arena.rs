//! Levels a game packs in its own declared vertex format are pooled once, by the engine, in a
//! pool of that format beside the engine formats.
use super::*;
use crate::draw::mesh_arena::MeshArena;
use crate::draw::prepared::{DeclaredLevel, PreparedLod, PreparedMesh, prepare_mesh};
use crate::object::layout::GeometryLayout;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_plan::{
    AttributeFormat, DeclaredAttribute, DeclaredFormatId, DeclaredVertexFormat, DeclaredVertices,
    SceneAffineMatrix, SceneSkeleton, SceneSkinPose, SkeletonHandle,
};

const STRIDE: u32 = 12;

fn position_format() -> DeclaredVertexFormat {
    DeclaredVertexFormat {
        name: "position".into(),
        skinned: false,
        stride: STRIDE,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    }
}

fn declared_lod(vertices: u32) -> PreparedLod {
    let indices: Vec<u32> = (0..vertices).collect();
    PreparedLod {
        layout: GeometryLayout::Static,
        declared: Some(DeclaredLevel {
            id: 0,
            stride: STRIDE,
        }),
        vertices: vec![7; (vertices * STRIDE) as usize],
        indices: indices
            .iter()
            .flat_map(|index| index.to_le_bytes())
            .collect(),
        transition: None,
        index_count: vertices,
        card_whole: true,
    }
}

fn engine_lod() -> PreparedLod {
    PreparedLod {
        layout: GeometryLayout::Static,
        declared: None,
        vertices: vec![1; usize::try_from(GeometryLayout::Static.vertex_stride() * 3).unwrap()],
        indices: [0_u32, 1, 2].iter().flat_map(|i| i.to_le_bytes()).collect(),
        transition: None,
        index_count: 3,
        card_whole: true,
    }
}

#[test]
fn declared_levels_share_one_chunk_of_their_own_pool() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census();
    let before = census.snapshot().get(ResourceClass::Mesh);
    let meshes = vec![
        PreparedMesh {
            lods: vec![declared_lod(3)],
        },
        PreparedMesh {
            lods: vec![engine_lod()],
        },
        PreparedMesh {
            lods: vec![declared_lod(4)],
        },
    ];
    let expected: u64 = meshes
        .iter()
        .flat_map(|mesh| &mesh.lods)
        .map(|lod| (lod.vertices.len() + lod.indices.len()) as u64)
        .sum();
    let gpu = MeshArena::new(1 << 20)
        .upload(context.device(), census, &meshes, |mesh, _| {
            u32::try_from(mesh).ok()
        })
        .unwrap();
    let (first, engine, second) = (&gpu[0].lods[0], &gpu[1].lods[0], &gpu[2].lods[0]);
    assert!(
        first.vertices.buffer() == second.vertices.buffer(),
        "declared levels of one format share a chunk"
    );
    assert!(
        first.vertices.buffer() != engine.vertices.buffer(),
        "engine vertices are another pool, so another buffer"
    );
    assert_eq!((first.vertices.first(), second.vertices.first()), (0, 3));
    assert_eq!(
        (first.declared.map(|draw| draw.format), engine.declared),
        (Some(0), None)
    );
    assert_eq!(
        census.snapshot().get(ResourceClass::Mesh) - before,
        expected
    );
}

#[test]
fn a_declared_level_is_prepared_as_its_own_bytes_and_stride() {
    let bytes: Box<[u8]> = vec![3; 3 * STRIDE as usize].into();
    let lod = SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: bytes.clone(),
            unpack: None,
        },
        vec![0, 1, 2].into(),
        ([0; 3], [1_000; 3]),
    );
    let mesh = SceneMesh::new(vec![lod]).unwrap();
    let prepared = prepare_mesh(0, &mesh, &[position_format()]).unwrap();
    let level = &prepared.lods[0];
    assert_eq!(
        level.declared,
        Some(DeclaredLevel {
            id: 0,
            stride: STRIDE
        })
    );
    assert_eq!(level.vertices, bytes.to_vec());
    assert_eq!(level.index_count, 3);
}

/// One engine card placed at the origin, and with `declared`, a declared-format mesh placed in
/// front of it that no engine program may draw.
fn scene_with(declared: bool) -> RenderScene {
    let mut meshes = vec![card(None)];
    let mut objects = vec![SceneObject::new(
        identity(),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    )];
    if declared {
        meshes.push(declared_mesh());
        objects.push(SceneObject::new(
            identity(),
            MeshHandle::from_raw(1),
            MaterialHandle::from_raw(0),
        ));
    }
    let geometry = SceneGeometry::new(meshes, objects)
        .and_then(|geometry| geometry.with_declared_formats(vec![position_format()]))
        .expect("the fixture geometry validates");
    RenderScene::new(SceneParts {
        resources: SceneResources::new(
            vec![white_texture()],
            vec![material(SceneAlphaMode::Opaque, false)],
        )
        .expect("the fixture resources validate"),
        geometry,
        terrain: None,
        effects: Some(effects()),
    })
    .expect("the fixture scene validates")
}

/// A large triangle in the 12-byte position format, covering the card if anything drew it.
fn declared_mesh() -> SceneMesh {
    let corners: [[f32; 3]; 3] = [[-50.0, -50.0, 1.0], [50.0, -50.0, 1.0], [0.0, 50.0, 1.0]];
    let bytes: Vec<u8> = corners
        .iter()
        .flatten()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let lod = SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: bytes.into(),
            unpack: None,
        },
        vec![0, 1, 2].into(),
        ([-1_000, -2_000, 0], [1_000, -1_000, 2_000]),
    );
    SceneMesh::new(vec![lod]).unwrap()
}

#[test]
fn a_declared_level_is_never_drawn_by_an_engine_program() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let frame = super::compaction::unlit(super::compaction::pose_at(0));
    let plain = super::compaction::Rig::over(&scene_with(false), false)
        .render(&frame)
        .pixels;
    let mut rig = super::compaction::Rig::over(&scene_with(true), false);
    assert!(
        rig.gpu.meshes[1].lods[0].declared.is_some(),
        "the declared mesh is resident"
    );
    assert_eq!(rig.render(&frame).pixels, plain);
}

#[test]
fn a_replacement_that_adds_a_declared_level_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let frame = super::compaction::unlit(super::compaction::pose_at(0));
    let source = scene_with(false);
    let mut rig = super::compaction::Rig::over(&source, false);
    let before = rig.render(&frame).pixels;
    assert!(
        before.chunks_exact(4).any(|texel| texel != &before[..4]),
        "the card is visible"
    );
    let handle = MeshHandle::from_raw(0);
    source
        .clone()
        .replace_mesh(handle, declared_mesh())
        .unwrap();
    let replacement = super::append::mesh_replacement(&source, 0, &declared_mesh());
    let refused = rig.gpu.replace_resources_prepared(
        rig.context.device(),
        rig.context.submission(),
        &rig.pipelines,
        &replacement,
    );
    assert!(
        matches!(
            refused,
            Err(DrawError::NeedsRebuild {
                item: "mesh",
                index: 0,
                reason: "its declared levels need an unpack slot the upload did not make",
            })
        ),
        "{refused:?}"
    );
    assert_eq!(rig.render(&frame).pixels, before);
}

#[test]
fn prepare_declared_sets_geometry_layout_from_format_skinned() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let skinned_format = DeclaredVertexFormat {
        name: "skinned-position".into(),
        skinned: true,
        stride: STRIDE,
        attributes: position_format().attributes,
    };
    let static_mesh = declared_mesh();
    let skinned_lod = SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(1),
            bytes: vec![0; STRIDE as usize * 3].into(),
            unpack: None,
        },
        vec![0, 1, 2].into(),
        ([-1_000; 3], [1_000; 3]),
    )
    .with_skin_declaration(SkeletonHandle::from_raw(0), 2)
    .unwrap();
    let skinned_mesh = SceneMesh::new(vec![skinned_lod]).unwrap();
    let skeleton =
        SceneSkeleton::new(vec![None, Some(0)], vec![SceneAffineMatrix::IDENTITY; 2]).unwrap();
    let pose = SceneSkinPose::rest_pose(2).unwrap();
    let geometry = SceneGeometry::new_with_skinning_resources(
        vec![static_mesh, skinned_mesh],
        Vec::new(),
        vec![skeleton],
        vec![pose],
    )
    .unwrap()
    .with_declared_formats(vec![position_format(), skinned_format])
    .unwrap();
    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(Vec::new(), Vec::new()).unwrap(),
        geometry,
        terrain: None,
        effects: None,
    })
    .unwrap();
    let prepared = super::super::PreparedScene::new(&scene).unwrap();
    assert_eq!(
        prepared.meshes[0].lods[0].layout,
        GeometryLayout::Static,
        "the ordinary declared format stays static"
    );
    assert_eq!(
        prepared.meshes[1].lods[0].layout,
        GeometryLayout::Skinned,
        "the skinned declaration selects the skinned layout"
    );
}
