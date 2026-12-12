use super::*;

#[test]
fn generated_tangents_are_rejected_in_strict_and_reported_in_lossy() {
    // The `textured` fixture has no authored TANGENT, so loading it generates
    // an area-weighted basis. Strict refuses a generated frame (item 2), and
    // lossy reports GeneratedTangents after the material losses.
    let source = textured(&json!({"normalTexture":{"index":0}}));
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    let primitive = &asset.meshes()[0].primitives[0];
    assert!(!primitive.authored_tangents);
    assert!(primitive.tangents_generated());
    assert_eq!(asset.validate_stock(primitive).unwrap_err().slot, "TANGENT");
    let mat = asset.material(primitive.material).unwrap();
    let (_, _, losses) = primitive
        .clone()
        .into_stock_with_losses(mat, asset.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::GeneratedTangents]);
}

#[test]
fn generated_frames_from_collapsed_uvs_pass_the_shared_predicate() {
    // Zero UV scale collapses every triangle's UV derivative; the fallback
    // frame stays valid and generated-tangent reporting still applies.
    let source = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"scale":[0.0,0.0]}}}}));
    for (space, expected) in [
        (GltfSpace::Authored, [0, 1_000_000, 0, -1_000_000]),
        (GltfSpace::EngineScene, [0, 0, 1_000_000, -1_000_000]),
    ] {
        let options = GltfOptions {
            space,
            ..GltfOptions::default()
        };
        let asset = load_glb(&source, options).unwrap();
        let primitive = &asset.meshes()[0].primitives[0];
        for vertex in primitive.mesh.lods()[0].vertices() {
            let tangent = vertex.tangent_micro.unwrap();
            assert!(crate::SceneVertex::tangent_frame_is_valid(
                vertex.normal_micro,
                tangent
            ));
        }
        assert!(primitive.tangents_generated());
        assert_eq!(
            (
                primitive.mesh.lods()[0].indices(),
                mesh_frames(primitive.mesh())
            ),
            (&[0, 1, 2, 0, 2, 3][..], vec![Some(expected); 4]),
        );
    }
}

#[test]
fn authored_frame_validation_uses_quantized_vertex_directions() {
    let base = quad(5123, json!({}), &[]);
    let bad_normal = edit_glb(&base, |_, bin| {
        bin[68..72].copy_from_slice(&0.000_000_4_f32.to_le_bytes());
    });
    for (bytes, vertex, reason) in [
        (bad_normal, 1, "NORMAL"),
        (
            edit_glb(&base, |_, bin| {
                bin[68..72].copy_from_slice(&f32::NAN.to_le_bytes());
            }),
            1,
            "NORMAL",
        ),
        (
            with_tangents(&base, [f32::INFINITY, 0.0, 0.0, 1.0]),
            0,
            "TANGENT",
        ),
        (
            with_tangents(&base, [1.0, 0.0, 0.0, 0.999_999_9]),
            0,
            "TANGENT",
        ),
        (with_tangents(&base, [0.0, 0.0, 0.0, 1.0]), 0, "TANGENT"),
        (
            with_tangents(&base, [0.000_000_4, 0.0, 1.0, 1.0]),
            0,
            "TANGENT",
        ),
    ] {
        for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
            let options = GltfOptions {
                space,
                ..GltfOptions::default()
            };
            assert!(
                matches!(load_glb(&bytes, options), Err(GltfError::InvalidVertexFrame {
                mesh: 0, primitive: 0, vertex: actual, attribute,
            }) if actual == vertex && attribute == reason)
            );
        }
    }
}

#[test]
fn v_only_and_two_axis_mirrors_keep_authored_tangents() {
    for (scale, expected) in [
        ([2.0, -3.0], [0, 1_000_000, 0, -1_000_000]),
        ([-2.0, -3.0], [0, -1_000_000, 0, 1_000_000]),
    ] {
        let mirror = textured(&json!({"normalTexture":{"index":0,"extensions":{
            "KHR_texture_transform":{"scale":scale}}}}));
        let authored = with_tangents(&mirror, [0., 1., 0., 1.]);
        assert_eq!(stock_tangents(&authored), [Some(expected); 4]);
    }
}

#[test]
fn regenerated_tangent_budget_failure_keeps_the_loader_error() {
    let source = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"rotation":0.7}}}}));
    let source = edit_glb(&source, |_, bin| {
        // Fold the second UV triangle onto the first.
        bin[108..112].copy_from_slice(&[255, 255, 0, 0]);
    });
    let source = with_tangents(&source, [1., 0., 0., 1.]);
    let asset = load_glb(
        &source,
        GltfOptions {
            limits: GltfLimits {
                max_vertices: 4,
                ..GltfLimits::default()
            },
            ..GltfOptions::default()
        },
    )
    .unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    let error = primitive
        .clone()
        .into_stock_with_losses(material, asset.white_texture)
        .unwrap_err();
    assert_eq!(error.slot, "normalTexture");
    let source = std::error::Error::source(&error).and_then(|e| e.downcast_ref::<GltfError>());
    assert!(matches!(
        source,
        Some(GltfError::Limit {
            resource: "vertices",
            limit: 4
        })
    ));
}

#[test]
fn distinct_source_vertices_at_a_tangent_split_keep_their_streams() {
    // Every duplicated stream carries a distinct value per source vertex,
    // so the split copies the right corner's position, both UV sets and
    // colour instead of an arbitrary one.
    let expected_colors = [
        [1, 2, 3, 4],
        [7, 8, 9, 10],
        [11, 12, 13, 14],
        [15, 16, 17, 18],
    ];
    let bytes = edit_glb(
        &textured(&json!({"normalTexture":{"index":0}})),
        |_, bin| {
            // Fold the second triangle's first UV corner onto the first
            // triangle's, mirroring the w lane so the frames split.
            bin[108..112].copy_from_slice(&[255, 255, 0, 0]);
            for (dst, rgba) in bin[128..144].chunks_exact_mut(4).zip(expected_colors) {
                dst.copy_from_slice(&rgba);
            }
        },
    );
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let p = &asset.meshes()[0].primitives[0];
    let lod = &p.mesh.lods()[0];
    let idx: Vec<_> = lod.indices().iter().map(|&index| index as usize).collect();
    assert_eq!(lod.vertices().len(), 6);
    // The seam vertex appears in both triangles with opposite handedness.
    let seam = [idx[0], idx[3]];
    assert_ne!(seam[0], seam[1]);
    for (triangle, expected) in [[1_000_000, 0, 0, -1_000_000], [0, 1_000_000, 0, 1_000_000]]
        .into_iter()
        .enumerate()
    {
        for &i in &idx[triangle * 3..triangle * 3 + 3] {
            assert_eq!(lod.vertices()[i].tangent_micro, Some(expected));
        }
    }
    for (&i, source) in idx.iter().zip([0, 1, 2, 0, 2, 3]) {
        assert_eq!(
            p.colors().unwrap()[i].map(f32::to_bits),
            expected_colors[source].map(|c| (f32::from(c) * 255.0_f32.recip()).to_bits())
        );
    }
    assert_ne!(
        lod.vertices()[seam[0]].tangent_micro.unwrap()[3],
        lod.vertices()[seam[1]].tangent_micro.unwrap()[3]
    );
    // The duplicated streams agree between the two frames of the seam.
    {
        let [a, b] = seam;
        assert_eq!(
            p.positions[a].map(f32::to_bits),
            p.positions[b].map(f32::to_bits)
        );
        assert_eq!(
            lod.vertices()[a].texcoord_micro,
            lod.vertices()[b].texcoord_micro
        );
        let uv1 = p.uv_set(1).unwrap();
        assert_eq!(uv1[a].map(f32::to_bits), uv1[b].map(f32::to_bits));
        let colors = p.colors.as_ref().unwrap();
        assert_eq!(colors[a].map(f32::to_bits), colors[b].map(f32::to_bits));
    }
}

#[test]
fn stock_major_regeneration_uses_authored_position_deltas() {
    use glam::Vec3;

    let origin_x = 99_999_232.0_f32;
    let points = [
        [origin_x, 0.0, 0.0],
        [origin_x + 8.0, 0.0, 0.0],
        [origin_x + 8.0, 8.0, 0.0],
        [origin_x, 8.0, 0.0],
    ];
    assert_eq!(
        (origin_x * 1000.0).to_bits(),
        ((origin_x + 8.0) * 1000.0).to_bits()
    );
    let angle = 0.5_f32;
    let source = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"rotation":angle}}}}));
    let source = with_tangents(&source, [1.0, 0.0, 0.0, 1.0]);
    let source = edit_glb(&source, |_, bin| {
        for (dst, lane) in bin.chunks_exact_mut(4).zip(points.into_iter().flatten()) {
            dst.copy_from_slice(&lane.to_le_bytes());
        }
    });
    let asset = load_glb(
        &source,
        GltfOptions {
            space: GltfSpace::EngineScene,
            ..GltfOptions::default()
        },
    )
    .unwrap();
    let (_, primitive, raw) = asset.instances().next().unwrap();
    let (mesh, _, losses) = primitive
        .clone()
        .into_stock_with_losses(raw, asset.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::RegeneratedTangents]);
    let [origin, east, _, north] = points.map(Vec3::from_array);
    let tangent = ((east - origin) * angle.cos() - (north - origin) * angle.sin()).normalize();
    let expected = [tangent.x, -tangent.z, tangent.y, -1.0]
        .map(|v| (f64::from(v) * 1_000_000.0).round().to_i64().unwrap());
    for vertex in mesh.lods()[0].vertices() {
        assert_eq!(vertex.tangent_micro, Some(expected));
    }
}

#[test]
fn followup_rotated_singular_uv_transform_has_no_directional_derivatives() {
    let fixture = |scale: [i32; 2]| {
        let bytes = textured(&json!({"normalTexture":{"index":0,"extensions":{
            "KHR_texture_transform":{"rotation":0.7,"scale":scale}
        }}}));
        edit_glb(&bytes, |_, bin| {
            for (dst, u) in bin[96..112]
                .chunks_exact_mut(4)
                .zip([1_u16, 10001, 11000, 7])
            {
                dst[..2].copy_from_slice(&u.to_le_bytes());
            }
        })
    };
    let source = fixture([1, 0]);
    let point = load_glb(&fixture([0, 0]), GltfOptions::default()).unwrap();
    let expected = mesh_frames(point.meshes()[0].primitives[0].mesh());
    let generated = load_glb(&source, GltfOptions::default()).unwrap();
    let authored = load_glb(
        &with_tangents(&source, [1., 0., 0., 1.]),
        GltfOptions::default(),
    )
    .unwrap();
    let (_, primitive, material) = authored.instances().next().unwrap();
    let (mesh, _, losses) = primitive
        .clone()
        .into_stock_with_losses(material, authored.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::RegeneratedTangents]);
    assert_eq!(
        (
            mesh_frames(generated.meshes()[0].primitives[0].mesh()),
            mesh_frames(&mesh)
        ),
        (expected.clone(), expected)
    );
}

#[test]
fn followup_authored_tangent_uv_provenance_survives_disabled_normal_map() {
    let source = |scale| {
        with_tangents(
            &textured(&json!({
                "normalTexture":{"index":0,"texCoord":1,"scale":scale}
            })),
            [0., 1., 0., 1.],
        )
    };
    let expected = stock_tangents(&source(1.0));
    assert_eq!(expected, [Some([0, 1_000_000, 0, 1_000_000]); 4]);
    let asset = load_glb(&source(0.0), GltfOptions::default()).unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    let mut material = material.clone();
    material.normal_scale = 1.0;
    let (mesh, _) = primitive
        .clone()
        .into_stock(&material, asset.white_texture)
        .unwrap();
    assert_eq!(mesh_frames(&mesh), expected);
}
