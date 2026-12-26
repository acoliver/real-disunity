use super::*;
use crate::scene::{
    AttributeFormat, DeclaredAttribute, DeclaredFormatId, DeclaredVertexFormat, DeclaredVertices,
    SceneGeometry, SceneMaterial, SceneMaterialParts, SceneMesh, SceneMeshLod, SceneObject,
    SceneParts, SceneResources, SceneTexture, SceneTransform, TexelFormat, TextureColorSpace,
    TextureHandle,
};

fn format() -> DeclaredVertexFormat {
    DeclaredVertexFormat {
        name: "position".into(),
        skinned: false,
        stride: 12,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    }
}

pub(super) fn mesh(format_id: u16, bytes: usize, indices: Vec<u32>) -> SceneMesh {
    SceneMesh::new(vec![SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(format_id),
            bytes: vec![0; bytes].into_boxed_slice(),
            unpack: None,
        },
        indices.into_boxed_slice(),
        ([0; 3], [0; 3]),
    )])
    .expect("packed mesh structure validates")
}

pub(super) fn scene() -> RenderScene {
    let texture = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![255; 4].into(),
    };
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 500_000,
        metalness_micro: 0,
        alpha_mode: crate::scene::SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .expect("material");
    let geometry = SceneGeometry::new(
        vec![mesh(0, 36, vec![0, 1, 2])],
        vec![SceneObject::new(
            SceneTransform::IDENTITY,
            MeshHandle::from_raw(0),
            crate::scene::MaterialHandle::from_raw(0),
        )],
    )
    .expect("geometry")
    .with_declared_formats(vec![format()])
    .expect("declared format");
    RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![texture], vec![material]).expect("resources"),
        geometry,
        terrain: None,
        effects: None,
    })
    .expect("scene")
}

pub(super) fn assert_append_rejected(
    candidate: SceneMesh,
    expected: fn(&SceneValidationError) -> bool,
) {
    let mut scene = scene();
    let before = scene.clone();
    let error = scene
        .append_resources(SceneAppend {
            meshes: vec![candidate],
            ..SceneAppend::default()
        })
        .expect_err("invalid packed mesh is refused");
    let SceneValidationError::AppendedEntry { source, .. } = error else {
        panic!("append error names the mesh");
    };
    assert!(expected(&source));
    assert_eq!(scene, before);
}

pub(super) fn assert_replace_rejected(
    candidate: SceneMesh,
    expected: fn(&SceneValidationError) -> bool,
) {
    let mut scene = scene();
    let before = scene.clone();
    let error = scene
        .replace_mesh(MeshHandle::from_raw(0), candidate)
        .expect_err("invalid packed mesh is refused");
    assert!(expected(&error));
    assert_eq!(scene, before);
}

fn byte_length(error: &SceneValidationError) -> bool {
    matches!(
        error,
        SceneValidationError::DeclaredVertexByteLength { stride: 12, .. }
    )
}

fn bad_index(error: &SceneValidationError) -> bool {
    matches!(
        error,
        SceneValidationError::IndexOutOfRange { limit: 1, .. }
    )
}

fn unknown_format(error: &SceneValidationError) -> bool {
    matches!(error, SceneValidationError::UnknownDeclaredFormat { id: 1 })
}

#[test]
fn append_rejects_declared_vertex_byte_length() {
    assert_append_rejected(mesh(0, 35, vec![0, 1, 2]), byte_length);
}

#[test]
fn append_rejects_index_outside_declared_vertex_table() {
    assert_append_rejected(mesh(0, 12, vec![0, 1, 1]), bad_index);
}

#[test]
fn append_rejects_unknown_declared_format() {
    assert_append_rejected(mesh(1, 36, vec![0, 1, 2]), unknown_format);
}

#[test]
fn replace_rejects_declared_vertex_byte_length() {
    assert_replace_rejected(mesh(0, 35, vec![0, 1, 2]), byte_length);
}

#[test]
fn replace_rejects_index_outside_declared_vertex_table() {
    assert_replace_rejected(mesh(0, 12, vec![0, 1, 1]), bad_index);
}

#[test]
fn replace_rejects_unknown_declared_format() {
    assert_replace_rejected(mesh(1, 36, vec![0, 1, 2]), unknown_format);
}
