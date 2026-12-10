use super::*;
use worldrunner_render_plan::{SceneBlend, SceneBlendKind, SceneLodMaterialSlot};

const CLEAR: u32 = 1;
const BACKING: u32 = 2;

fn blend_resources() -> SceneResources {
    let base = resources(false);
    let mask = material(
        SceneAlphaMode::Mask {
            cutoff_micro: 500_000,
        },
        true,
    );
    let blend = material(
        SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight)),
        true,
    )
    .with_alpha_factor(0)
    .unwrap();
    let mut textures = base.textures().to_vec();
    textures[1] = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![0, 0, 255, 255].into(),
    };
    SceneResources::new(textures, vec![mask, blend, base.materials()[1]]).unwrap()
}

fn placement(mesh: u32, material: u32, id: u8) -> SceneObject {
    SceneObject::new(
        identity(),
        MeshHandle::from_raw(mesh),
        MaterialHandle::from_raw(material),
    )
    .with_contour_id(id)
}

#[test]
fn gpu_contour_coplanar_zero_alpha_blend_cannot_label_opaque_depth() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for prepass in [false, true] {
        let base = source(0, Shape::Quad, prepass);
        let scene = base
            .with_resources(
                blend_resources(),
                SceneGeometry::new(
                    base.geometry().meshes().to_vec(),
                    vec![placement(0, BACKING, 0), placement(0, CLEAR, 255)],
                )
                .unwrap(),
                base.effects().cloned(),
            )
            .unwrap();
        let mut rig = Rig::new(&context, &scene, 1);
        rig.frame.unlit = true;
        let result = rig.draw(&context);
        let center = (12 * SIZE[0] + 16) as usize;
        assert!(is_backing(&result.color[center * 4..center * 4 + 4]));
        assert!(!is_backing(&result.color[..4]));
        let ids = result.mask.unwrap();
        assert_eq!(ids[center], 0, "zero-alpha blend labeled coplanar depth");
        assert!(ids.iter().all(|&id| id == 0));
    }
}

fn is_backing(pixel: &[u8]) -> bool {
    pixel[2] > pixel[0] && pixel[2] > pixel[1]
}

fn transition_mesh(levels: &[SceneMeshLod], materials: [u32; 2]) -> SceneMesh {
    let lods = levels
        .iter()
        .zip(materials)
        .map(|(lod, material)| {
            lod.clone()
                .with_material_slots(vec![
                    SceneLodMaterialSlot::new(MaterialHandle::from_raw(material), 0..6).unwrap(),
                ])
                .unwrap()
        })
        .collect();
    SceneMesh::with_distances(lods, vec![100, 20_000]).unwrap()
}

#[test]
fn gpu_contour_filters_each_transition_half_by_its_own_material() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let geometry = lod_material::transition_scene(500_000);
    let levels = geometry.geometry().meshes()[0].lods();
    let effects = source(0, Shape::Quad, false).effects().cloned();
    for masked_half in [0, 1] {
        let mut selected = [CLEAR; 2];
        selected[masked_half] = 0;
        let mut backing = [BACKING; 2];
        backing[masked_half] = CLEAR;
        let scene = RenderScene::new(SceneParts {
            resources: blend_resources(),
            geometry: SceneGeometry::new(
                vec![
                    transition_mesh(levels, selected),
                    transition_mesh(levels, backing),
                ],
                vec![placement(0, BACKING, 255), placement(1, BACKING, 0)],
            )
            .unwrap(),
            terrain: None,
            effects: effects.clone(),
        })
        .unwrap();
        let mut rig = Rig::new(&context, &scene, 1);
        rig.frame = frame_from(pose());
        rig.frame.unlit = true;
        let image = rig.draw(&context);
        let mut masked = 0;
        let mut coplanar = 0;
        for (pixel, id) in image.color.chunks_exact(4).zip(image.mask.unwrap()) {
            let red = pixel[0] > pixel[1] && pixel[0] > pixel[2];
            masked += usize::from(red);
            coplanar += usize::from(is_backing(pixel));
            assert_eq!(id, if red { 255 } else { 0 }, "colour {pixel:?}");
        }
        assert!(masked > 10 && coplanar > 10, "{masked}, {coplanar}");
    }
}
