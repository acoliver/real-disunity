use glam::Vec3;
use worldrunner_render_plan::{
    SceneAlphaMode, SceneBlend, SceneBlendKind, SceneBlendSortKey, SceneMaterial,
    SceneMaterialParts, TextureHandle,
};

fn parts(alpha_mode: SceneAlphaMode) -> SceneMaterialParts {
    SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode,
        double_sided: true,
    }
}

#[test]
fn blend_validates_each_kind_and_defaults_to_no_depth_or_shadow_writes() {
    for kind in [
        SceneBlendKind::Straight,
        SceneBlendKind::Premultiplied,
        SceneBlendKind::Additive,
    ] {
        let blend = SceneBlend::new(kind);
        let mode = SceneAlphaMode::Blend(blend);
        let material = SceneMaterial::new(parts(mode)).unwrap();
        assert_eq!(material.alpha_mode(), mode);
        assert_eq!(blend.kind, kind);
        assert!(!blend.depth_write);
        assert!(!blend.cast_shadows);
        assert!(material.double_sided());
        assert!(material.with_alpha_to_coverage(true).is_err());
        let explicit = SceneAlphaMode::Blend(SceneBlend {
            depth_write: true,
            cast_shadows: true,
            ..blend
        });
        assert_eq!(
            SceneMaterial::new(parts(explicit)).unwrap().alpha_mode(),
            explicit
        );
    }
    assert!(
        SceneMaterial::new(parts(SceneAlphaMode::Mask {
            cutoff_micro: 1_000_001
        }))
        .is_err()
    );
}

#[test]
fn sort_uses_view_depth_not_distance_then_object_id_for_ties() {
    let eye = Vec3::new(0., 10., 0.);
    let forward = -Vec3::Y;
    let key = |x, y, id| SceneBlendSortKey::new(Vec3::new(x, y, 0.), eye, forward, id);
    let mut order = [
        (key(100., 8., 0), 0),
        (key(0., 3., 2), 2),
        (key(-1., 3., 1), 1),
    ];
    order.sort_by_key(|&(key, _)| key);
    assert_eq!(order.map(|(_, id)| id), [1, 2, 0]);
    assert!(
        SceneBlendSortKey::new(Vec3::Y * 8., Vec3::ZERO, Vec3::Y, 0)
            < SceneBlendSortKey::new(Vec3::Y * 3., Vec3::ZERO, Vec3::Y, 1)
    );
}
