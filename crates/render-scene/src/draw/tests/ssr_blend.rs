use super::*;

fn make_scene(pane: Option<(u32, bool)>, enabled: bool) -> RenderScene {
    use worldrunner_render_plan::{SceneBlend, SceneBlendKind};
    let base = source(true, false);
    let mut meshes = base.geometry().meshes().to_vec();
    let mut objects = base.geometry().objects().to_vec();
    let mut materials = base.resources().materials().to_vec();
    if let Some((alpha, depth_write)) = pane {
        meshes.push(quad());
        materials.push(
            SceneMaterial::new(SceneMaterialParts {
                albedo: TextureHandle::from_raw(0),
                normal: None,
                roughness_metallic: None,
                ambient_occlusion: None,
                self_illumination: None,
                roughness_micro: 800_000,
                metalness_micro: 0,
                alpha_mode: SceneAlphaMode::Blend(SceneBlend {
                    depth_write,
                    ..SceneBlend::new(SceneBlendKind::Straight)
                }),
                double_sided: true,
            })
            .unwrap()
            .with_alpha_factor(alpha)
            .unwrap(),
        );
        objects.push(SceneObject::new(
            SceneTransform::from_uniform_scale([0, -300, 700], 4_000_000),
            MeshHandle::from_raw(1),
            MaterialHandle::from_raw(1),
        ));
    }
    RenderScene::new(SceneParts {
        resources: SceneResources::new(base.resources().textures().to_vec(), materials).unwrap(),
        geometry: SceneGeometry::new(meshes, objects).unwrap(),
        terrain: None,
        effects: Some(
            base.effects()
                .unwrap()
                .clone()
                .with_ssr(SceneSsr {
                    enabled,
                    ..request()
                })
                .unwrap(),
        ),
    })
    .unwrap()
}

pub(super) fn check_blended_reflections() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let bare = make_scene(None, true);
    let covered = make_scene(Some((1_000_000, false)), true);
    let maps = environment(&context);
    let render_r = |source: &RenderScene| {
        let consumers = if source
            .effects()
            .unwrap()
            .ssr()
            .is_some_and(|ssr| ssr.enabled)
        {
            SceneEnvironmentConsumers::Both
        } else {
            SceneEnvironmentConsumers::Water
        };
        let frame =
            render_selected_environment(&context, source, 1, &maps, &frame(source), consumers);
        channel(&context, frame.targets().texture(), 0, 0)
    };
    let bare = render_r(&bare);
    let covered = render_r(&covered);
    let mut inside = 0;
    for y in 12..20 {
        for x in 12..20 {
            let i = y * 32 + x;
            if (covered[i] - covered[16 * 32 + 16]).abs() < 0.002
                && (bare[i] - covered[i]).abs() > 0.02
            {
                inside += 1;
            }
        }
    }
    assert!(
        inside > 30,
        "water showed through the opaque pane on {inside} covered pixels"
    );

    let disabled = render_r(&make_scene(None, false));
    let hits: Vec<_> = (16 * 32..30 * 32)
        .filter(|&i| {
            (13..19).contains(&(i % 32))
                && bare[i] - disabled[i] > 0.005
                && (covered[i] - covered[16 * 32 + 16]).abs() < 0.002
        })
        .collect();
    assert!(
        hits.len() >= 4,
        "SSR-on must brighten water under the pane: {hits:?}"
    );
    // Disabling SSR also removes its environment from the pane shader. Measure the
    // pane colour separately so its lighting does not count as a water reflection.
    let covered_off = render_r(&make_scene(Some((1_000_000, false)), false));
    for depth_write in [false, true] {
        let on = render_r(&make_scene(Some((500_000, depth_write)), true));
        let off = render_r(&make_scene(Some((500_000, depth_write)), false));
        for &i in &hits {
            let expected = 0.5 * (bare[i] + covered[i]);
            assert!(
                (on[i] - expected).abs() < 0.002,
                "{i}, depth write {depth_write}: {} != {expected}",
                on[i]
            );
            let reflection = 0.5 * (bare[i] - disabled[i]);
            let pane_lighting = 0.5 * (covered[i] - covered_off[i]);
            let observed = on[i] - off[i] - pane_lighting;
            assert!(
                (observed - reflection).abs() < 0.002,
                "{i}, depth write {depth_write}: partial reflection {observed} != {reflection}"
            );
        }
    }
}
