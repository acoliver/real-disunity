use super::*;
use crate::scene::effects::{
    SceneAmbient, SceneAntiAlias, SceneCamera, SceneColorGrading, SceneEffectsParts,
    SceneShadowCascades, SceneSky, SceneSun,
};
use crate::scene::geometry::SceneVertex;
use crate::scene::resource::{TexelFormat, TextureColorSpace, TextureEncoding};

pub(super) fn texture() -> crate::scene::resource::SceneTexture {
    crate::scene::resource::SceneTexture::Encoded {
        encoding: TextureEncoding::OpaqueExact,
        color_space: TextureColorSpace::Linear,
        bytes: Vec::new().into(),
    }
}

pub(super) fn effects() -> SceneEffects {
    SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: SceneSky::ProceduralHemisphere {
            zenith: SceneColor {
                red: 96,
                green: 148,
                blue: 220,
            },
            horizon: SceneColor {
                red: 208,
                green: 226,
                blue: 240,
            },
        },
        sun: SceneSun {
            direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
            irradiance_micro: 800_000,
        },
        ambient: SceneAmbient {
            sky_irradiance_micro: 200_000,
            ground_irradiance_micro: 80_000,
        },
        shadows: SceneShadowCascades::new(vec![8_000, 32_000], 10_000)
            .expect("synthetic cascades validate"),
        ssao: Some(SceneSsao {
            receiver: crate::SceneSsaoReceiver::Nearest,
            depth_footprint: crate::SceneSsaoDepthFootprint::default(),
            kernel: crate::SceneSsaoKernel::Hemisphere,
            filter: crate::SceneSsaoFilter::DepthAwareBox,
            sample_count: 16,
            bias_millimeters: 10,
            radius_millimeters: 1_200,
            intensity_micro: 1_000_000,
            horizon_angle_millidegrees: 90_000,
        }),
        camera: SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 2_000_000,
        },
        grading: SceneColorGrading {
            exposure_micro: 1_000_000,
            contrast_micro: 1_000_000,
            saturation_micro: 1_000_000,
        },
        post: Vec::new(),
        anti_alias: SceneAntiAlias::Disabled,
    })
    .expect("synthetic effects validate")
}

fn mesh() -> SceneMesh {
    let vertex = SceneVertex {
        tangent_micro: None,
        position_millimeters: [0, 0, 0],
        normal_micro: [0, 1_000_000, 0],
        texcoord_micro: [0, 0],
    };
    SceneMesh::new(vec![
        SceneMeshLod::new(0, vec![vertex], vec![0, 0, 0], None).expect("synthetic lod validates"),
    ])
    .expect("synthetic mesh validates")
}

pub(super) fn scene_with(
    objects: Vec<SceneObject>,
    terrain: Option<crate::scene::terrain::SceneTerrain>,
) -> Result<RenderScene, SceneValidationError> {
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 500_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .expect("synthetic material validates");
    let resources =
        SceneResources::new(vec![texture()], vec![material]).expect("synthetic resources validate");
    RenderScene::new(SceneParts {
        resources,
        geometry: SceneGeometry::new(vec![mesh()], objects)?,
        terrain,
        effects: Some(effects()),
    })
}

pub(super) fn object(mesh: u32, material: u32) -> SceneObject {
    SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(mesh),
        MaterialHandle::from_raw(material),
    )
}

pub(super) fn terrain(materials: Vec<MaterialHandle>) -> crate::scene::terrain::SceneTerrain {
    let surfaces = materials
        .into_iter()
        .map(|material| SceneTerrainSurface::new(material, SceneTerrainAppearance::NEUTRAL))
        .collect();
    crate::scene::terrain::SceneTerrain::new(crate::scene::terrain::SceneTerrainParts {
        columns: 2,
        rows: 2,
        origin_east_millimeters: 0,
        origin_north_millimeters: 0,
        sample_spacing_millimeters: 600,
        heights_millimeters: vec![0; 4],
        surface_indices: vec![0; 4],
        surfaces,
        lod_policy: TerrainLodPolicy::FullResolution,
    })
    .expect("synthetic terrain validates")
}

#[test]
fn placement_edits_share_resource_generations_and_validate_new_references() {
    let scene = scene_with(
        vec![object(0, 0)],
        Some(terrain(vec![MaterialHandle::from_raw(0)])),
    )
    .unwrap();
    let edited = scene
        .with_objects_and_effects(vec![object(0, 0)], scene.effects().cloned())
        .unwrap();
    assert_eq!(
        scene.resources().textures().as_ptr(),
        edited.resources().textures().as_ptr()
    );
    assert_eq!(
        scene.resources().materials().as_ptr(),
        edited.resources().materials().as_ptr()
    );
    assert_eq!(
        scene.geometry().meshes().as_ptr(),
        edited.geometry().meshes().as_ptr()
    );
    assert!(std::ptr::eq(
        scene.terrain().unwrap(),
        edited.terrain().unwrap()
    ));
    assert!(
        scene
            .with_objects_and_effects(vec![object(1, 0)], None)
            .is_err()
    );
    assert!(
        scene
            .with_objects_and_effects(vec![object(0, 1)], None)
            .is_err()
    );
}

#[test]
fn contour_references_are_checked_at_every_scene_replacement() {
    let scene = scene_with(vec![object(0, 0)], None).unwrap();
    let selected = object(0, 0).with_contour_id(255);
    assert!(
        scene
            .with_objects_and_effects(vec![selected], None)
            .is_err()
    );
    assert!(
        scene
            .with_objects_and_effects(vec![selected], Some(effects()))
            .is_err()
    );
    let mut styles = vec![None; 256];
    styles[255] = Some(SceneContourStyle::default());
    let defined = effects()
        .with_contours(SceneContours::new([1920, 1080], styles.clone()).unwrap())
        .unwrap();
    let selected_scene = scene
        .with_objects_and_effects(vec![selected], Some(defined))
        .unwrap();
    assert!(selected_scene.validate().is_ok());
    assert!(
        selected_scene
            .with_resources(
                selected_scene.resources().clone(),
                selected_scene.geometry().clone(),
                None
            )
            .is_err()
    );
}

#[test]
fn object_handles_must_address_their_tables() {
    assert!(scene_with(vec![object(0, 0)], None).is_ok());
    assert!(matches!(
        scene_with(vec![object(1, 0)], None),
        Err(SceneValidationError::HandleOutOfRange {
            resource: "mesh",
            handle: 1,
            ..
        })
    ));
    assert!(matches!(
        scene_with(vec![object(0, 1)], None),
        Err(SceneValidationError::HandleOutOfRange {
            resource: "material",
            handle: 1,
            ..
        })
    ));
}

#[test]
fn terrain_palette_must_address_the_material_table() {
    assert!(scene_with(Vec::new(), Some(terrain(vec![MaterialHandle::from_raw(0)])),).is_ok());
    assert!(matches!(
        scene_with(
            Vec::new(),
            Some(terrain(vec![
                MaterialHandle::from_raw(0),
                MaterialHandle::from_raw(1)
            ])),
        ),
        Err(SceneValidationError::HandleOutOfRange {
            resource: "material",
            handle: 1,
            ..
        })
    ));
}

#[test]
fn dome_sky_texture_must_address_the_texture_table() {
    let parts = SceneParts {
        resources: SceneResources::new(Vec::new(), Vec::new()).expect("empty tables validate"),
        geometry: SceneGeometry::new(Vec::new(), Vec::new()).expect("empty geometry validates"),
        terrain: None,
        effects: Some(dome_sky_effects()),
    };
    assert!(matches!(
        RenderScene::new(parts),
        Err(SceneValidationError::HandleOutOfRange {
            resource: "texture",
            handle: 0,
            ..
        })
    ));
}

pub(super) fn dome_sky_effects() -> SceneEffects {
    let base = effects();
    SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: SceneSky::DomeTexture {
            texture: TextureHandle::from_raw(0),
        },
        sun: *base.sun(),
        ambient: *base.ambient(),
        shadows: base.shadows().clone(),
        ssao: base.ssao().copied(),
        camera: *base.camera(),
        grading: *base.grading(),
        post: Vec::new(),
        anti_alias: SceneAntiAlias::Disabled,
    })
    .expect("dome sky effects validate")
}

#[test]
fn empty_tables_are_representable_without_references() {
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,

        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 500_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .expect("synthetic material validates");
    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(
            vec![crate::scene::resource::SceneTexture::Texels {
                format: TexelFormat::R8Unorm,
                color_space: TextureColorSpace::Linear,
                width: 1,
                height: 1,
                mips: 1,
                bytes: vec![0].into(),
            }],
            vec![material],
        )
        .expect("resources validate"),
        geometry: SceneGeometry::new(Vec::new(), Vec::new()).expect("empty geometry validates"),
        terrain: None,
        effects: Some(effects()),
    })
    .expect("scene without objects validates");
    assert_eq!(scene.geometry().objects().len(), 0);
    assert!(scene.terrain().is_none());
}

#[test]
fn contour_ids_require_styles_at_whole_scene_and_replacement_boundaries() {
    let selected = object(0, 0).with_contour_id(255);
    assert!(scene_with(vec![selected], None).is_err());
    let base = scene_with(vec![object(0, 0)], None).unwrap();
    let mut styles = vec![None; 256];
    styles[255] = Some(SceneContourStyle::default());
    let effects = effects()
        .with_contours(SceneContours::new([1920, 1080], styles).unwrap())
        .unwrap();
    let selected_scene = base
        .with_objects_and_effects(vec![selected], Some(effects))
        .unwrap();
    assert!(selected_scene.validate().is_ok());
    assert!(base.with_objects_and_effects(vec![selected], None).is_err());
    assert!(
        base.with_objects_and_effects(vec![selected], Some(self::effects()))
            .is_err()
    );
    assert!(
        base.with_objects_and_effects(
            vec![selected.with_contour_id(1)],
            selected_scene.effects().cloned()
        )
        .is_err()
    );
    assert!(
        selected_scene
            .with_resources(
                selected_scene.resources().clone(),
                selected_scene.geometry().clone(),
                Some(self::effects()),
            )
            .is_err()
    );
    assert!(
        selected_scene
            .with_objects_and_effects(vec![selected.with_contour_id(0)], None,)
            .is_ok()
    );
}

#[test]
fn a_style_table_defines_styles_only_when_a_nonzero_id_has_one() {
    assert!(!SceneContours::default().defines_styles());
    let mut styles = vec![None; 256];
    assert!(
        !SceneContours::new([1920, 1080], styles.clone())
            .unwrap()
            .defines_styles()
    );
    for id in [1, 255] {
        styles[id] = Some(SceneContourStyle::default());
        assert!(
            SceneContours::new([1920, 1080], styles.clone())
                .unwrap()
                .defines_styles()
        );
        styles[id] = None;
    }
}

#[test]
fn emission_color_is_optional_and_can_be_set_without_a_map() {
    let scene = scene_with(vec![], None).unwrap();
    let material = scene.resources().materials()[0];
    assert_eq!(material.self_illumination(), None);
    assert_eq!(material.emission_color(), None);
    let channels = [4_000_000, 750_000, 0];
    let color = crate::SceneEmissionColor::new(channels).unwrap();
    let material = material.with_emission_color(color);
    assert_eq!(material.emission_color().unwrap().channels(), channels);
    assert_eq!(material.self_illumination(), None);
    SceneResources::new(vec![texture()], vec![material]).unwrap();
}

#[test]
fn clearing_emission_color_restores_the_original_material() {
    let scene = scene_with(vec![], None).unwrap();
    let original = scene.resources().materials()[0];
    let black = original.with_emission_color(crate::SceneEmissionColor::new([0; 3]).unwrap());
    assert_eq!(black.emission_color().unwrap().channels(), [0; 3]);
    let cleared = black.without_emission_color();
    assert_eq!(cleared.emission_color(), None);
    assert_eq!(cleared, original);
}

#[test]
fn emission_color_checks_each_channel_against_its_hdr_bound() {
    assert!(crate::SceneEmissionColor::new([64_000_000; 3]).is_ok());
    for channel in 0..3 {
        let mut rgb = [0; 3];
        rgb[channel] = 64_000_001;
        assert_eq!(
            crate::SceneEmissionColor::new(rgb),
            Err(SceneValidationError::RangeViolation {
                part: "emission colour channel",
                minimum: 0,
                maximum: 64_000_000,
                observed: 64_000_001,
            })
        );
    }
}

#[test]
fn emission_color_is_refused_on_terrain_palette_materials() {
    let scene = scene_with(vec![], Some(terrain(vec![MaterialHandle::from_raw(0)]))).unwrap();
    let material = scene.resources().materials()[0]
        .with_emission_color(crate::SceneEmissionColor::new([1_000_000; 3]).unwrap());
    let resources = SceneResources::new(vec![texture()], vec![material]).unwrap();
    assert!(matches!(
        scene.with_resources(
            resources,
            scene.geometry().clone(),
            scene.effects().cloned()
        ),
        Err(SceneValidationError::UnsupportedInput {
            part: "terrain material emission colour"
        })
    ));
}

#[test]
fn celestial_mesh_rejects_a_blend_material() {
    let atmosphere = SceneAtmosphere {
        celestial_composition: SceneCelestialComposition::Inherit,
        celestial_exposure_micro: None,
        background_depth_policy: SceneBackgroundDepthPolicy::ConstantDistance,
        scattering: None,
        horizon_radiance_micro: [0; 3],
        zenith_radiance_micro: [0; 3],
        gradient_exponent_micro: 1_000_000,
        sun_angular_radius_millidegrees: 0,
        fog: None,
        discs: vec![],
        meshes: vec![SceneCelestialMesh {
            direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
            lighting: SceneCelestialLighting::default(),
            tint: SceneTint::new([1_000_000; 3]).unwrap(),
            anchor_millimeters: None,
            angular_radius_millidegrees: 1000,
            distance_millimeters: 10_000,
            model_radius_millimeters: 1000,
            rotation: SceneRotation::IDENTITY,
            mesh: MeshHandle::from_raw(0),
            material: MaterialHandle::from_raw(0),
        }],
        background_distance_millimeters: 20_000,
    };
    let effects = effects().with_atmosphere(atmosphere).unwrap();
    for alpha_mode in [
        SceneAlphaMode::Opaque,
        SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight)),
    ] {
        let material = SceneMaterial::new(SceneMaterialParts {
            albedo: TextureHandle::from_raw(0),
            normal: None,
            roughness_metallic: None,
            ambient_occlusion: None,
            self_illumination: None,
            roughness_micro: 500_000,
            metalness_micro: 0,
            alpha_mode,
            double_sided: false,
        })
        .unwrap();
        let result = RenderScene::new(SceneParts {
            resources: SceneResources::new(vec![texture()], vec![material]).unwrap(),
            geometry: SceneGeometry::new(vec![mesh()], vec![]).unwrap(),
            terrain: None,
            effects: Some(effects.clone()),
        });
        if matches!(alpha_mode, SceneAlphaMode::Blend(_)) {
            assert_eq!(
                result.unwrap_err(),
                SceneValidationError::CelestialBlendMaterial {
                    material: MaterialHandle::from_raw(0)
                }
            );
        } else {
            assert!(result.is_ok());
        }
    }
}

fn terrain_palette(alpha_mode: SceneAlphaMode) -> SceneResources {
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode,
        double_sided: false,
    })
    .unwrap();
    SceneResources::new(vec![texture()], vec![material]).unwrap()
}

fn terrain_surface() -> SceneTerrain {
    use crate::{SceneTerrainAppearance, SceneTerrainParts, SceneTerrainSurface, TerrainLodPolicy};
    SceneTerrain::new(SceneTerrainParts {
        columns: 2,
        rows: 2,
        origin_east_millimeters: 0,
        origin_north_millimeters: 0,
        sample_spacing_millimeters: 1000,
        heights_millimeters: vec![0; 4],
        surface_indices: vec![0; 4],
        surfaces: vec![SceneTerrainSurface::new(
            MaterialHandle::from_raw(0),
            SceneTerrainAppearance::NEUTRAL,
        )],
        lod_policy: TerrainLodPolicy::FullResolution,
    })
    .unwrap()
}

#[test]
fn terrain_edit_refuses_blended_surface_material() {
    let scene = RenderScene::new(SceneParts {
        resources: terrain_palette(SceneAlphaMode::Blend(SceneBlend::new(
            SceneBlendKind::Straight,
        ))),
        geometry: SceneGeometry::new(vec![], vec![]).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap();
    assert_eq!(
        scene
            .with_terrain(Some(std::sync::Arc::new(terrain_surface())))
            .unwrap_err(),
        SceneValidationError::TerrainBlendMaterial {
            material: MaterialHandle::from_raw(0)
        }
    );
}

#[test]
fn terrain_material_table_replacement_refuses_blended_surface_material() {
    let scene = RenderScene::new(SceneParts {
        resources: terrain_palette(SceneAlphaMode::Opaque),
        geometry: SceneGeometry::new(vec![], vec![]).unwrap(),
        terrain: Some(terrain_surface()),
        effects: None,
    })
    .unwrap();
    let resources = terrain_palette(SceneAlphaMode::Blend(SceneBlend::new(
        SceneBlendKind::Straight,
    )));
    assert_eq!(
        scene
            .with_resources(resources, scene.geometry().clone(), None)
            .unwrap_err(),
        SceneValidationError::TerrainBlendMaterial {
            material: MaterialHandle::from_raw(0)
        }
    );
}

#[test]
fn emission_color_is_refused_on_layered_terrain_palette_materials() {
    let (terrain, textures) = super::terrain_layered_tests::layered_palette_fixture();
    let base = scene_with(vec![], None).unwrap();
    let palette_material = base.resources().materials()[0];
    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(textures.clone(), vec![palette_material]).unwrap(),
        geometry: base.geometry().clone(),
        terrain: Some(terrain),
        effects: base.effects().cloned(),
    })
    .expect("the layered palette validates without emission");
    let material = palette_material
        .with_emission_color(crate::SceneEmissionColor::new([1_000_000; 3]).unwrap());
    let resources = SceneResources::new(textures, vec![material]).unwrap();
    assert!(matches!(
        scene.with_resources(
            resources,
            scene.geometry().clone(),
            scene.effects().cloned()
        ),
        Err(SceneValidationError::UnsupportedInput {
            part: "terrain material emission colour"
        })
    ));
}

#[test]
fn skin_pose_and_scene_edits_share_unchanged_tables() {
    let base = scene_with(vec![object(0, 0)], None).unwrap();
    let skeleton = SceneSkeleton::new(vec![None], vec![SceneAffineMatrix::IDENTITY]).unwrap();
    let pose = SceneSkinPose::rest_pose(1).unwrap();
    let format = DeclaredVertexFormat {
        name: "position".into(),
        skinned: false,
        stride: 12,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    };
    let geometry = SceneGeometry::new_with_skinning_resources(
        base.geometry().meshes().to_vec(),
        vec![object(0, 0), object(0, 0)],
        vec![skeleton],
        vec![pose.clone(), pose],
    )
    .unwrap()
    .with_declared_formats(vec![format])
    .unwrap();
    let decal = SceneDecal {
        priority: 0,
        transform: SceneTransform::IDENTITY,
        dimensions_millimeters: [1000; 3],
        material: MaterialHandle::from_raw(0),
        axis: SceneDecalAxis::Z,
        edge_fade_micro: 0,
        angle_cutoff_micro: 0,
        angle_fade_micro: 0,
        receivers: SceneDecalReceivers::ALL,
        mapping: SceneDecalMapping::default(),
        write_mask: SceneDecalWriteMask::default(),
        alpha_test_cutoff_micro: None,
        color_modifier: SceneDecalColorModifier::default(),
    };
    let scene = base
        .with_resources(base.resources().clone(), geometry, base.effects().cloned())
        .unwrap()
        .with_decals(vec![decal])
        .unwrap();

    let next_pose = scene.geometry().skin_poses()[0]
        .advanced(vec![SceneAffineMatrix {
            translation_millimeters: [9, 0, 0],
            ..SceneAffineMatrix::IDENTITY
        }])
        .unwrap();
    let posed = scene
        .with_skin_poses(&[(SkinPoseHandle::from_raw(0), next_pose.clone())])
        .unwrap();
    assert_eq!(posed.geometry().skin_poses()[0], next_pose);
    assert_eq!(
        scene.geometry().skin_poses()[0],
        SceneSkinPose::rest_pose(1).unwrap()
    );
    assert_eq!(
        posed.geometry().objects().as_ptr(),
        scene.geometry().objects().as_ptr()
    );
    assert_eq!(
        posed.geometry().skeletons().as_ptr(),
        scene.geometry().skeletons().as_ptr()
    );
    assert_eq!(
        posed.geometry().declared_formats().as_ptr(),
        scene.geometry().declared_formats().as_ptr()
    );
    assert_eq!(
        posed.geometry().meshes().as_ptr(),
        scene.geometry().meshes().as_ptr()
    );
    assert_eq!(posed.decals().as_ptr(), scene.decals().as_ptr());

    let re_objected = scene
        .with_objects_and_effects(vec![object(0, 0)], scene.effects().cloned())
        .unwrap();
    assert_eq!(
        re_objected.geometry().skeletons().as_ptr(),
        scene.geometry().skeletons().as_ptr()
    );
    assert_eq!(
        re_objected.geometry().skin_poses().as_ptr(),
        scene.geometry().skin_poses().as_ptr()
    );
    assert_eq!(
        re_objected.geometry().declared_formats().as_ptr(),
        scene.geometry().declared_formats().as_ptr()
    );
    assert_eq!(re_objected.decals().as_ptr(), scene.decals().as_ptr());

    let with_terrain = scene
        .with_terrain(Some(std::sync::Arc::new(terrain(vec![
            MaterialHandle::from_raw(0),
        ]))))
        .unwrap();
    assert_eq!(
        with_terrain.geometry().objects().as_ptr(),
        scene.geometry().objects().as_ptr()
    );
    assert_eq!(with_terrain.decals().as_ptr(), scene.decals().as_ptr());
}
