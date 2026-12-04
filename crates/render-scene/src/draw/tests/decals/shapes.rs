use super::*;

fn image(format: TexelFormat, size: [u32; 2], pixel: &[u8]) -> SceneTexture {
    let mips = if size == [4, 4] { 3 } else { 2 };
    let texels: u32 = (0..mips)
        .map(|level| (size[0] >> level) * (size[1] >> level))
        .sum();
    SceneTexture::Texels {
        format,
        color_space: TextureColorSpace::Linear,
        width: size[0],
        height: size[1],
        mips,
        bytes: pixel.repeat(texels as usize).into_boxed_slice(),
    }
}

fn scene() -> RenderScene {
    let base = source(false, false);
    let mut textures = vec![base.resources().textures()[0].clone()];
    let mut materials = vec![base.resources().materials()[0]];
    let mut decals = Vec::new();
    for (i, color, normal, surface) in [
        (0, [220, 28, 17, 255], [155, 90], [64, 0, 5, 255]),
        (1, [17, 220, 28, 255], [90, 155], [135, 0, 13, 255]),
        (2, [28, 17, 220, 255], [94, 98], [180, 0, 70, 255]),
    ] {
        let a = 1 + i * 3;
        let size = if i == 1 { [2, 2] } else { [4, 4] };
        textures.extend([
            image(TexelFormat::Rgba8Unorm, size, &color),
            image(TexelFormat::Rg8Unorm, [4, 4], &normal),
            image(TexelFormat::Rgba8Unorm, size, &surface),
        ]);
        materials.push(
            SceneMaterial::new(SceneMaterialParts {
                albedo: TextureHandle::from_raw(a),
                normal: (i != 1).then_some(TextureHandle::from_raw(a + 1)),
                roughness_metallic: Some(TextureHandle::from_raw(a + 2)),
                ambient_occlusion: None,
                self_illumination: None,
                roughness_micro: 1_000_000,
                metalness_micro: 0,
                alpha_mode: SceneAlphaMode::Opaque,
                double_sided: false,
            })
            .unwrap(),
        );
        let mut d = decal();
        d.material = MaterialHandle::from_raw(i + 1);
        d.transform.position_millimeters[0] = (i64::from(i) - 1) * 620;
        d.dimensions_millimeters = [520, 1000, 1000];
        d.edge_fade_micro = 0;
        decals.push(d);
    }
    base.with_resources(
        SceneResources::new(textures, materials).unwrap(),
        base.geometry().clone(),
        Some(effects()),
    )
    .unwrap()
    .with_decals(decals)
    .unwrap()
}

#[test]
fn mixed_decal_shapes_validate_on_cpu() {
    let scene = scene();
    crate::draw::decals::validate_decal_materials(&scene).unwrap();
    let selection = crate::draw::decals::test_selections(&scene);
    let layers_and_arrays: Vec<_> = selection
        .into_iter()
        .map(|[_, albedo, _, flags]| (albedo, flags & 255, (flags >> 8) & 255, (flags >> 21) & 7))
        .collect();
    assert_eq!(
        layers_and_arrays,
        [(0, 1, 1, 0), (0, 0, 1, 0b101), (1, 2, 2, 0)]
    );
}

#[test]
fn mixed_decal_shapes_sample_each_material() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mixed = scene();
    let base = capture(&context, &mixed.with_decals(vec![]).unwrap(), 1);
    let mut expected = base.clone();
    for &placement in mixed.decals() {
        let solo = capture(&context, &mixed.with_decals(vec![placement]).unwrap(), 1);
        let mut count = 0;
        for ((pixel, base), solo) in expected
            .chunks_exact_mut(4)
            .zip(base.chunks_exact(4))
            .zip(solo.chunks_exact(4))
        {
            if solo != base {
                assert_eq!(pixel, base, "projection footprints overlap");
                pixel.copy_from_slice(solo);
                count += 1;
            }
        }
        assert!(count > 0, "solo decal produced no pixels");
    }
    assert_eq!(capture(&context, &mixed, 1), expected);
}
