//! `pick_indexed` must agree with the per-placement `pick` and skip separated groups.
use glam::Vec3;
use worldrunner_camera::ScreenRay;
use worldrunner_render_plan::*;

fn material(double_sided: bool) -> SceneMaterial {
    SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 500_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided,
    })
    .unwrap()
}

fn vertices(positions: &[[i64; 3]]) -> Vec<SceneVertex> {
    positions
        .iter()
        .map(|&position_millimeters| SceneVertex {
            tangent_micro: None,
            position_millimeters,
            normal_micro: [0, 0, 1_000_000],
            texcoord_micro: [0; 2],
        })
        .collect()
}

/// Mesh 0 is a triangle, mesh 1 a box. Material 0 is single-sided, material 1 double-sided.
fn scene() -> RenderScene {
    let triangle = SceneMeshLod::new(
        0,
        vertices(&[[-1000, -1000, 0], [1000, -1000, 0], [0, 1000, 0]]),
        vec![0, 1, 2],
        None,
    )
    .unwrap();
    let corners: Vec<[i64; 3]> = [-1000, 1000]
        .into_iter()
        .flat_map(|z| {
            [[-1000, -1000], [1000, -1000], [1000, 1000], [-1000, 1000]].map(|[x, y]| [x, y, z])
        })
        .collect();
    let cube = SceneMeshLod::new(
        0,
        vertices(&corners),
        vec![
            0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5, 2, 3, 7, 2, 7,
            6, 3, 0, 4, 3, 4, 7,
        ],
        None,
    )
    .unwrap();
    let meshes = vec![
        SceneMesh::new(vec![triangle]).unwrap(),
        SceneMesh::new(vec![cube]).unwrap(),
    ];
    let resources = SceneResources::new(
        vec![SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: vec![255; 4].into_boxed_slice(),
        }],
        vec![material(false), material(true)],
    )
    .unwrap();
    RenderScene::new(SceneParts {
        resources,
        geometry: SceneGeometry::new(meshes, vec![]).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap()
}

fn placement(mesh: u32, material: u32, transform: SceneTransform) -> SceneObject {
    SceneObject::new(
        transform,
        MeshHandle::from_raw(mesh),
        MaterialHandle::from_raw(material),
    )
}

fn at(x: i64, y: i64, z: i64) -> SceneObject {
    placement(
        0,
        0,
        SceneTransform::from_uniform_scale([x, y, z], 1_000_000),
    )
}

fn ray(origin: [f32; 3], direction: [f32; 3]) -> ScreenRay {
    ScreenRay {
        origin_meters: Vec3::from_array(origin),
        direction: Vec3::from_array(direction),
    }
}

/// Small deterministic generator so failures reproduce without a dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u32) -> u32 {
        u32::try_from(self.next() % u64::from(bound)).unwrap()
    }

    fn unit(&mut self) -> f32 {
        f32::from(u16::try_from(self.below(65_536)).unwrap()) / 65_535.0
    }

    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
}

fn random_object(rng: &mut Rng, span: u32) -> SceneObject {
    let position = [0; 3].map(|_| i64::from(rng.below(span)) * 1000 - i64::from(span) * 500);
    let magnitude = 500_000 + i64::from(rng.below(1_500_000));
    let sign = |rng: &mut Rng| if rng.below(3) == 0 { -1 } else { 1 };
    let basis = [
        [magnitude * sign(rng), 0, 0],
        [0, magnitude * sign(rng), 0],
        [0, 0, magnitude * sign(rng)],
    ];
    placement(
        rng.below(2),
        rng.below(2),
        SceneTransform::from_basis(position, basis),
    )
}

fn random_ray(rng: &mut Rng, span: f32) -> ScreenRay {
    let origin = [0; 3].map(|_| rng.range(-span, span));
    let mut direction = [0; 3].map(|_| rng.range(-1.0, 1.0));
    if rng.below(4) == 0 {
        // Axis-aligned rays exercise the zero-direction slab branch.
        direction[usize::try_from(rng.below(3)).unwrap()] = 0.0;
    }
    ray(origin, direction)
}

#[test]
fn indexed_pick_matches_per_placement_pick() {
    let scene = scene();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut hits, mut misses) = (0, 0);
    for round in 0..40 {
        let span = 4 + rng.below(10);
        let count = 5 + rng.below(120);
        let mut objects: Vec<_> = (0..count)
            .map(|id| {
                (
                    ObjectId(u64::from(id * 7 % 131)),
                    random_object(&mut rng, span),
                )
            })
            .collect();
        // Coincident duplicates with distinct IDs force exact distance ties.
        for (offset, (id, object)) in objects.clone().into_iter().take(6).enumerate() {
            objects.push((ObjectId(id.0 + 1000 + offset as u64), object));
        }
        let index = PickIndex::new(&scene.pick_tables(), objects.iter().copied());
        assert_eq!(index.len(), objects.len());
        for _ in 0..60 {
            let ray = random_ray(&mut rng, f32::from(u16::try_from(span).unwrap()) * 0.7);
            let keep = u64::from(rng.below(4));
            let include = |id: ObjectId| keep == 0 || id.0 % 4 != keep;
            let expected = scene.pick(ray, objects.iter().copied(), include);
            let actual = scene.pick_tables().pick_indexed(ray, &index, include);
            assert_eq!(actual, expected, "round {round} ray {ray:?}");
            if expected.is_some() {
                hits += 1;
            } else {
                misses += 1;
            }
        }
    }
    assert!(hits > 200 && misses > 200, "hits {hits} misses {misses}");
}

#[test]
fn indexed_pick_resolves_coincident_ties_to_the_lowest_id() {
    let scene = scene();
    let objects = [
        (ObjectId(9), at(0, 0, 0)),
        (ObjectId(3), at(0, 0, 0)),
        (ObjectId(6), at(0, 0, 0)),
    ];
    let index = PickIndex::new(&scene.pick_tables(), objects);
    let down = ray([0.0, 0.0, 10.0], [0.0, 0.0, -1.0]);
    assert_eq!(
        scene
            .pick_tables()
            .pick_indexed(down, &index, |_| true)
            .unwrap()
            .object,
        ObjectId(3)
    );
    let hit = scene
        .pick_tables()
        .pick_indexed(down, &index, |id| id != ObjectId(3))
        .unwrap();
    assert_eq!(hit.object, ObjectId(6));
    assert_eq!(Some(hit), scene.pick(down, objects, |id| id != ObjectId(3)));
    assert!(
        scene
            .pick_tables()
            .pick_indexed(down, &index, |_| false)
            .is_none()
    );
}

#[test]
fn indexed_pick_keeps_degenerate_rays_and_empty_indexes_missing() {
    let scene = scene();
    let empty = PickIndex::new(&scene.pick_tables(), std::iter::empty());
    assert!(empty.is_empty());
    let down = ray([0.0, 0.0, 10.0], [0.0, 0.0, -1.0]);
    assert!(
        scene
            .pick_tables()
            .pick_indexed(down, &empty, |_| true)
            .is_none()
    );
    let index = PickIndex::new(&scene.pick_tables(), [(ObjectId(0), at(0, 0, 0))]);
    for bad in [
        ray([0.0, 0.0, 10.0], [0.0; 3]),
        ray([f32::NAN, 0.0, 10.0], [0.0, 0.0, -1.0]),
        ray([0.0, 0.0, 10.0], [f32::INFINITY, 0.0, 0.0]),
    ] {
        assert!(
            scene
                .pick_tables()
                .pick_indexed(bad, &index, |_| true)
                .is_none()
        );
    }
}

/// `groups` clusters of `per_group` placements, 1 km apart along X.
fn separated_groups(groups: i64, per_group: i64) -> Vec<(ObjectId, SceneObject)> {
    (0..groups * per_group)
        .map(|id| {
            let (group, member) = (id / per_group, id % per_group);
            let object = at(group * 1_000_000 + member % 8 * 2500, member / 8 * 2500, 0);
            (ObjectId(id.cast_unsigned()), object)
        })
        .collect()
}

#[test]
fn a_full_miss_over_separated_groups_tests_far_fewer_bounds_than_placements() {
    let scene = scene();
    let objects = separated_groups(32, 64);
    let index = PickIndex::new(&scene.pick_tables(), objects.iter().copied());
    let above = ray([0.0, -50_000.0, 500.0], [0.0, 0.0, 1.0]);
    let (hit, work) = scene
        .pick_tables()
        .pick_indexed_measured(above, &index, |_| true);
    assert!(hit.is_none());
    assert!(work.bounds_tests * 50 < objects.len(), "{work:?}");
    let between = ray([500.0, -5.0, 0.0], [0.0, 1.0, 0.0]);
    let (hit, work) = scene
        .pick_tables()
        .pick_indexed_measured(between, &index, |_| true);
    assert!(hit.is_none());
    assert!(work.bounds_tests * 50 < objects.len(), "{work:?}");
}

#[test]
fn a_localized_hit_tests_about_one_group_not_the_scene() {
    let scene = scene();
    let objects = separated_groups(32, 64);
    let index = PickIndex::new(&scene.pick_tables(), objects.iter().copied());
    let down = ray([5000.0, 0.0, 10.0], [0.0, 0.0, -1.0]);
    let (hit, work) = scene
        .pick_tables()
        .pick_indexed_measured(down, &index, |_| true);
    assert_eq!(hit, scene.pick(down, objects.iter().copied(), |_| true));
    assert!(hit.is_some());
    assert!(work.bounds_tests * 8 < objects.len(), "{work:?}");
}

#[test]
fn overlapping_placements_still_return_the_nearest_of_many_candidates() {
    let scene = scene();
    let objects: Vec<_> = (0..500)
        .map(|id| (ObjectId(id), at(0, 0, i64::try_from(id).unwrap() * 10)))
        .collect();
    let index = PickIndex::new(&scene.pick_tables(), objects.iter().copied());
    let down = ray([0.0, 0.0, 100.0], [0.0, 0.0, -1.0]);
    let hit = scene
        .pick_tables()
        .pick_indexed(down, &index, |_| true)
        .unwrap();
    assert_eq!(
        Some(hit),
        scene.pick(down, objects.iter().copied(), |_| true)
    );
    assert_eq!(hit.object, ObjectId(499));
}
