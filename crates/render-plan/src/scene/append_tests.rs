use super::*;
use crate::scene::{
    MaterialHandle, MeshHandle, SceneAlphaMode, SceneGeometry, SceneLodMaterialSlot, SceneMaterial,
    SceneMaterialParts, SceneMesh, SceneMeshLod, SceneObject, SceneParts, SceneResources,
    SceneSpecularCube, SceneTexture, SceneTransform, SceneVertex, TexelFormat, TextureColorSpace,
    TextureHandle,
};

#[path = "replacement_tests.rs"]
mod replacements;

fn texture(value: u8) -> SceneTexture {
    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![value, value, value, 255].into(),
    }
}

fn material_on(texture: u32) -> SceneMaterial {
    SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(texture),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 500_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .unwrap()
}

fn lod(slots: Option<Vec<SceneLodMaterialSlot>>) -> SceneMeshLod {
    let vertices = [[0, 0, 0], [1000, 0, 0], [0, 1000, 0]]
        .into_iter()
        .map(|position| SceneVertex {
            tangent_micro: None,
            position_millimeters: position,
            normal_micro: [0, 0, 1_000_000],
            texcoord_micro: [0, 0],
        })
        .collect();
    let lod = SceneMeshLod::new(0, vertices, vec![0, 1, 2], None).unwrap();
    match slots {
        Some(slots) => lod.with_material_slots(slots).unwrap(),
        None => lod,
    }
}

fn mesh() -> SceneMesh {
    SceneMesh::new(vec![lod(None)]).unwrap()
}

fn mesh_with_slot(material: u32) -> SceneMesh {
    let slot = SceneLodMaterialSlot::new(MaterialHandle::from_raw(material), 0..3).unwrap();
    SceneMesh::new(vec![lod(Some(vec![slot]))]).unwrap()
}

fn object(mesh: u32, material: u32) -> SceneObject {
    SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(mesh),
        MaterialHandle::from_raw(material),
    )
}

fn build(
    textures: Vec<SceneTexture>,
    materials: Vec<SceneMaterial>,
    meshes: Vec<SceneMesh>,
) -> RenderScene {
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, materials).unwrap(),
        geometry: SceneGeometry::new(meshes, vec![object(0, 0)]).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap()
}

fn base() -> RenderScene {
    build(
        vec![texture(10), texture(20)],
        vec![material_on(0)],
        vec![mesh()],
    )
}

fn payload_address(scene: &RenderScene, index: usize) -> *const u8 {
    match &scene.resources().textures()[index] {
        SceneTexture::Texels { bytes, .. } => bytes.as_ptr(),
        _ => panic!("texels"),
    }
}

#[test]
fn appended_scene_equals_the_full_replacement() {
    let mut scene = base();
    scene
        .append_resources(SceneAppend {
            textures: vec![texture(30)],
            materials: vec![material_on(1), material_on(2)],
            meshes: vec![mesh(), mesh_with_slot(2)],
        })
        .unwrap();
    let full = build(
        vec![texture(10), texture(20), texture(30)],
        vec![material_on(0), material_on(1), material_on(2)],
        vec![mesh(), mesh(), mesh_with_slot(2)],
    );
    assert_eq!(scene, full);
}

#[test]
fn append_keeps_existing_payloads_in_place() {
    let mut scene = base();
    let before = [payload_address(&scene, 0), payload_address(&scene, 1)];
    scene
        .append_resources(SceneAppend {
            textures: vec![texture(30)],
            materials: vec![material_on(2)],
            meshes: vec![mesh()],
        })
        .unwrap();
    assert_eq!(
        [payload_address(&scene, 0), payload_address(&scene, 1)],
        before
    );
}

#[test]
fn replacements_keep_the_other_payloads_in_place() {
    let mut scene = build(
        vec![texture(10), texture(20)],
        vec![material_on(0)],
        vec![mesh(), mesh()],
    );
    let vertices = |scene: &RenderScene| scene.geometry().meshes()[0].lods()[0].vertices().as_ptr();
    let before = (payload_address(&scene, 0), vertices(&scene));
    scene
        .replace_texture(TextureHandle::from_raw(1), texture(99))
        .unwrap();
    scene
        .replace_mesh(MeshHandle::from_raw(1), mesh_with_slot(0))
        .unwrap();
    assert_eq!((payload_address(&scene, 0), vertices(&scene)), before);
}

#[test]
fn an_empty_append_changes_nothing() {
    let mut scene = base();
    scene.append_resources(SceneAppend::default()).unwrap();
    assert_eq!(scene, base());
}

#[test]
fn a_material_may_use_old_and_new_textures() {
    let mut scene = base();
    scene
        .append_resources(SceneAppend {
            textures: vec![texture(30)],
            materials: vec![material_on(1), material_on(2)],
            meshes: Vec::new(),
        })
        .unwrap();
    assert_eq!(scene.resources().materials().len(), 3);
    assert_eq!(scene.resources().textures().len(), 3);
}

#[test]
fn a_material_on_a_missing_texture_fails_and_leaves_the_scene_unchanged() {
    let mut scene = base();
    let error = scene
        .append_resources(SceneAppend {
            textures: vec![texture(30)],
            materials: vec![material_on(3)],
            meshes: vec![mesh()],
        })
        .unwrap_err();
    let SceneValidationError::AppendedEntry {
        table: "material",
        index: 1,
        source,
    } = error
    else {
        panic!("expected the appended material to be named");
    };
    assert!(matches!(
        *source,
        SceneValidationError::HandleOutOfRange {
            resource: "texture",
            handle: 3,
            limit: 3,
            ..
        }
    ));
    assert_eq!(scene, base());
}

#[test]
fn an_invalid_new_texture_fails_and_leaves_the_scene_unchanged() {
    let mut scene = base();
    let broken = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 2,
        height: 2,
        mips: 1,
        bytes: vec![0; 3].into(),
    };
    let error = scene
        .append_resources(SceneAppend {
            textures: vec![broken],
            materials: Vec::new(),
            meshes: Vec::new(),
        })
        .unwrap_err();
    assert!(matches!(
        error,
        SceneValidationError::AppendedEntry {
            table: "texture",
            index: 2,
            ..
        }
    ));
    assert_eq!(scene, base());
}

#[test]
fn a_new_mesh_slot_may_name_old_or_new_materials_but_not_missing_ones() {
    let mut scene = base();
    scene
        .append_resources(SceneAppend {
            textures: Vec::new(),
            materials: vec![material_on(1)],
            meshes: vec![mesh_with_slot(0), mesh_with_slot(1)],
        })
        .unwrap();
    let error = scene
        .append_resources(SceneAppend {
            textures: Vec::new(),
            materials: Vec::new(),
            meshes: vec![mesh_with_slot(2)],
        })
        .unwrap_err();
    let SceneValidationError::AppendedEntry {
        table: "mesh",
        index: 3,
        source,
    } = error
    else {
        panic!("expected the appended mesh to be named");
    };
    assert!(matches!(
        *source,
        SceneValidationError::HandleOutOfRange {
            resource: "material",
            handle: 2,
            ..
        }
    ));
    assert_eq!(scene.geometry().meshes().len(), 3);
}

#[test]
fn replacing_a_texture_keeps_every_handle() {
    let mut scene = base();
    scene
        .replace_texture(TextureHandle::from_raw(1), texture(99))
        .unwrap();
    let expected = build(
        vec![texture(10), texture(99)],
        vec![material_on(0)],
        vec![mesh()],
    );
    assert_eq!(scene, expected);
}

#[test]
fn replacing_a_texture_with_a_cube_that_a_material_samples_fails() {
    let mut scene = base();
    let cube = SceneTexture::SpecularCube(
        SceneSpecularCube::rgba16_float(4, 1, vec![0; 768].into()).unwrap(),
    );
    let error = scene
        .replace_texture(TextureHandle::from_raw(0), cube)
        .unwrap_err();
    assert!(matches!(
        error,
        SceneValidationError::UnsupportedInput { .. }
    ));
    assert_eq!(scene, base());
}

#[test]
fn replacing_a_missing_texture_or_mesh_names_the_table() {
    let mut scene = base();
    assert!(matches!(
        scene
            .replace_texture(TextureHandle::from_raw(2), texture(1))
            .unwrap_err(),
        SceneValidationError::HandleOutOfRange {
            resource: "texture",
            handle: 2,
            limit: 2,
            ..
        }
    ));
    assert!(matches!(
        scene
            .replace_mesh(MeshHandle::from_raw(1), mesh())
            .unwrap_err(),
        SceneValidationError::HandleOutOfRange {
            resource: "mesh",
            handle: 1,
            limit: 1,
            ..
        }
    ));
    assert_eq!(scene, base());
}

#[test]
fn replacing_a_mesh_keeps_handles_and_checks_its_material_slots() {
    let mut scene = base();
    scene
        .replace_mesh(MeshHandle::from_raw(0), mesh_with_slot(0))
        .unwrap();
    assert_eq!(scene.geometry().meshes()[0], mesh_with_slot(0));
    assert_eq!(scene.geometry().objects(), &[object(0, 0)]);
    let error = scene
        .replace_mesh(MeshHandle::from_raw(0), mesh_with_slot(1))
        .unwrap_err();
    assert!(matches!(
        error,
        SceneValidationError::HandleOutOfRange {
            resource: "material",
            handle: 1,
            ..
        }
    ));
    assert_eq!(scene.geometry().meshes()[0], mesh_with_slot(0));
}

fn skinned_mesh() -> SceneMesh {
    let influence = crate::scene::SceneSkinInfluence {
        joints: [0; 4],
        weights: [255, 0, 0, 0],
    };
    let lod = lod(None)
        .with_skin_influences(
            crate::scene::SkeletonHandle::from_raw(0),
            vec![influence; 3],
        )
        .unwrap();
    SceneMesh::new(vec![lod]).unwrap()
}

#[test]
fn an_appended_skinned_mesh_must_name_an_existing_skeleton() {
    let mut scene = base();
    let before = scene.clone();
    let error = scene
        .append_resources(SceneAppend {
            textures: Vec::new(),
            materials: Vec::new(),
            meshes: vec![skinned_mesh()],
        })
        .unwrap_err();
    let SceneValidationError::AppendedEntry {
        index: 1, source, ..
    } = error
    else {
        panic!("expected the appended mesh to be named: {error:?}");
    };
    assert!(matches!(
        *source,
        SceneValidationError::HandleOutOfRange {
            resource: "skeleton",
            ..
        }
    ));
    assert_eq!(scene, before);
}

#[test]
fn a_replacement_that_gains_a_skeleton_needs_a_pose_on_every_object_drawing_it() {
    let skeleton = crate::scene::SceneSkeleton::new(
        vec![None],
        vec![crate::scene::SceneAffineMatrix::IDENTITY],
    )
    .unwrap();
    let geometry = SceneGeometry::new_with_skinning_resources(
        vec![mesh()],
        vec![object(0, 0)],
        vec![skeleton],
        Vec::new(),
    )
    .unwrap();
    let mut scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![texture(10)], vec![material_on(0)]).unwrap(),
        geometry,
        terrain: None,
        effects: None,
    })
    .unwrap();
    let before = scene.clone();
    let error = scene
        .replace_mesh(MeshHandle::from_raw(0), skinned_mesh())
        .unwrap_err();
    assert_eq!(error, SceneValidationError::MissingSkinPose);
    assert_eq!(scene, before);
}

fn appended_tables() -> (SceneAppend, RenderScene) {
    let append = SceneAppend {
        textures: vec![texture(30)],
        materials: vec![material_on(1), material_on(2)],
        meshes: vec![mesh(), mesh_with_slot(2)],
    };
    let full = build(
        vec![texture(10), texture(20), texture(30)],
        vec![material_on(0), material_on(1), material_on(2)],
        vec![mesh(), mesh(), mesh_with_slot(2)],
    );
    (append, full)
}

#[test]
fn a_clone_appended_to_equals_an_independently_built_scene_and_leaves_the_original_alone() {
    let original = base();
    let mut clone = original.clone();
    assert_eq!(clone, original);
    let (append, full) = appended_tables();
    clone.append_resources(append).unwrap();
    assert_eq!(clone, full);
    assert_eq!(clone.geometry().meshes(), full.geometry().meshes());
    assert_eq!(clone.resources(), full.resources());
    assert_eq!(original, base());
    assert_eq!(original.geometry().meshes().len(), 1);
    assert_eq!(original.resources().textures().len(), 2);
    assert_ne!(clone, original);
}

#[test]
fn appending_to_the_original_leaves_an_earlier_clone_alone() {
    let mut original = base();
    let clone = original.clone();
    let (append, full) = appended_tables();
    original.append_resources(append).unwrap();
    assert_eq!(original, full);
    assert_eq!(clone, base());
}

#[test]
fn a_clone_with_a_replaced_mesh_leaves_the_original_alone() {
    let original = base();
    let mut clone = original.clone();
    clone
        .replace_mesh(MeshHandle::from_raw(0), mesh_with_slot(0))
        .unwrap();
    let expected = build(
        vec![texture(10), texture(20)],
        vec![material_on(0)],
        vec![mesh_with_slot(0)],
    );
    assert_eq!(clone, expected);
    assert_eq!(original, base());
}

#[test]
fn clones_of_an_appended_scene_compare_equal_and_diverge_independently() {
    let mut scene = base();
    let (append, full) = appended_tables();
    scene.append_resources(append).unwrap();
    let mut first = scene.clone();
    let second = scene.clone();
    assert_eq!(first, second);
    first
        .append_resources(SceneAppend {
            meshes: vec![mesh()],
            ..SceneAppend::default()
        })
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(first.geometry().meshes().len(), 4);
    assert_eq!(second, full);
    assert_eq!(scene, full);
}

fn packed_scene(format: TexelFormat, billboard: bool) -> RenderScene {
    use crate::scene::{
        BillboardPolicy, SceneImpostor, SceneImpostorChannels, SceneImpostorLayout,
    };
    let mut material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: Some(TextureHandle::from_raw(1)),
        ambient_occlusion: Some(TextureHandle::from_raw(1)),
        self_illumination: None,
        roughness_micro: 500_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .unwrap();
    material = material.with_impostor(
        SceneImpostor::new(SceneImpostorLayout::AzimuthElevation, [1, 1], 0, false)
            .unwrap()
            .with_channels(SceneImpostorChannels::RoughTranslucencyEmissionOcclusion),
    );
    let level = SceneMeshLod::new(
        0,
        lod(None).vertices().to_vec(),
        vec![0, 1, 2],
        billboard.then_some(BillboardPolicy::YawLocked),
    )
    .unwrap();
    build(
        vec![texture(255), scalar_texture(format)],
        vec![material],
        vec![SceneMesh::new(vec![level]).unwrap()],
    )
}

fn scalar_texture(format: TexelFormat) -> SceneTexture {
    SceneTexture::Texels {
        format,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![128; usize::try_from(format.bytes_per_texel()).unwrap()].into(),
    }
}

#[test]
fn replacing_a_billboard_with_a_fixed_mesh_checks_surface_channels_atomically() {
    let mut scene = packed_scene(TexelFormat::Rg8Unorm, true);
    let before = scene.clone();
    assert!(matches!(
        scene.replace_mesh(MeshHandle::from_raw(0), mesh()),
        Err(SceneValidationError::MissingTextureChannel {
            part: "material metalness",
            channel: crate::scene::TextureChannel::B
        })
    ));
    assert_eq!(scene, before);
}

#[test]
fn replacing_packed_rt_rechecks_fixed_mesh_surface_channels_atomically() {
    let mut scene = packed_scene(TexelFormat::Rgba8Unorm, false);
    let before = scene.clone();
    assert!(matches!(
        scene.replace_texture(
            TextureHandle::from_raw(1),
            scalar_texture(TexelFormat::Rg8Unorm)
        ),
        Err(SceneValidationError::MissingTextureChannel {
            part: "material metalness",
            channel: crate::scene::TextureChannel::B
        })
    ));
    assert_eq!(scene, before);
}
