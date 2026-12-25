//! Replacing several textures and meshes together: the batch draws what the same edits draw one
//! at a time, is refused as a whole, and updates each table of the whole scene once.
use std::sync::Arc;

use super::compaction::slot;
use super::*;
use crate::draw::{LentMesh, PreparedReplacements, ResourceReservations};
use worldrunner_render_gpu::configuration::{AllocationBudget, AllocationSet, Configuration};
use worldrunner_render_plan::{SceneReplacements, SceneValidationError};

const GREEN_565: u16 = 0x07e0;

/// A linear map whose every channel is one or zero.
fn mask(set: bool) -> SceneTexture {
    SceneTexture::Encoded {
        encoding: TextureEncoding::DdsContainer,
        color_space: TextureColorSpace::Linear,
        bytes: bc1_with_format(if set { WHITE_565 } else { 0 }, BC1_UNORM).into(),
    }
}

fn surface(albedo: u32, emission: Option<u32>) -> SceneMaterial {
    SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(albedo),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: emission.map(TextureHandle::from_raw),
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: true,
    })
    .unwrap()
}

/// A ground square reaching `half` millimetres from its centre.
fn square(half: i64) -> SceneMesh {
    let vertices = vec![
        vertex([-half, -half, 0], [0, 0]),
        vertex([half, -half, 0], [MICRO, 0]),
        vertex([half, half, 0], [MICRO, MICRO]),
        vertex([-half, half, 0], [0, MICRO]),
    ];
    let level = SceneMeshLod::new(0, vertices, vec![0, 1, 2, 0, 2, 3], None).unwrap();
    SceneMesh::new(vec![level]).unwrap()
}

fn placed(mesh: u32, material: u32, x: i64) -> SceneObject {
    let transform = SceneTransform {
        position_millimeters: [x, 0, 0],
        ..identity()
    };
    SceneObject::new(
        transform,
        MeshHandle::from_raw(mesh),
        MaterialHandle::from_raw(material),
    )
}

/// A red square with an empty emission map on the left, a white one on the right, and a mesh
/// that nothing places.
fn two_squares() -> RenderScene {
    RenderScene::new(SceneParts {
        resources: SceneResources::new(
            vec![texture(RED_565), mask(false), white_texture()],
            vec![surface(0, Some(1)), surface(2, None)],
        )
        .unwrap(),
        geometry: SceneGeometry::new(
            vec![square(800), square(700), square(600)],
            vec![placed(0, 0, -900), placed(1, 1, 900)],
        )
        .unwrap(),
        terrain: None,
        effects: Some(effects()),
    })
    .unwrap()
}

fn on_texture(index: u32, texture: SceneTexture) -> SceneReplacements {
    SceneReplacements {
        textures: vec![(TextureHandle::from_raw(index), texture)],
        ..SceneReplacements::default()
    }
}

fn on_mesh(index: u32, mesh: SceneMesh) -> SceneReplacements {
    SceneReplacements {
        meshes: vec![(MeshHandle::from_raw(index), mesh)],
        ..SceneReplacements::default()
    }
}

/// One edit for each texture and for each placed mesh.
fn edits() -> Vec<SceneReplacements> {
    vec![
        on_texture(0, texture(GREEN_565)),
        on_texture(1, mask(true)),
        on_texture(2, texture(RED_565)),
        on_mesh(0, square(500)),
        on_mesh(1, square(300)),
    ]
}

fn together(edits: Vec<SceneReplacements>) -> SceneReplacements {
    let mut batch = SceneReplacements::default();
    for edit in edits {
        batch.textures.extend(edit.textures);
        batch.meshes.extend(edit.meshes);
    }
    batch
}

/// A frame lit only by what the materials emit.
fn unlit_room() -> FrameUniform {
    FrameUniform {
        background_far_plane_meters: 0.0,
        sun_irradiance: glam::Vec3::ZERO,
        ambient_sky: glam::Vec3::ZERO,
        ambient_ground: glam::Vec3::ZERO,
        ..frame_from(pose())
    }
}

/// A resident scene and the source it was made from, changed together.
struct Room {
    context: GpuContext,
    pipelines: ScenePipelines,
    gpu: SceneGpu,
    source: RenderScene,
}

impl Room {
    fn new() -> Self {
        let context = context();
        let source = two_squares();
        let pipelines =
            ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1))
                .unwrap();
        let gpu =
            upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
        Self {
            context,
            pipelines,
            gpu,
            source,
        }
    }

    fn prepare(&self, replacements: &SceneReplacements) -> PreparedReplacements {
        PreparedReplacements::new(&self.source, replacements).unwrap()
    }

    fn replace(&mut self, replacements: SceneReplacements) -> Result<(), DrawError> {
        let prepared = self.prepare(&replacements);
        self.gpu.replace_resources_prepared(
            self.context.device(),
            self.context.submission(),
            &self.pipelines,
            &prepared,
        )?;
        self.source.replace_resources(replacements).unwrap();
        Ok(())
    }

    fn draw(&self, frame: &FrameUniform) -> Vec<u8> {
        draw_resident(&self.context, &self.gpu, &self.pipelines, frame)
    }

    /// How often the caster classes, the warmed sets and the blend summary were made.
    fn table_updates(&self) -> [usize; 3] {
        [
            self.gpu.objects.classifications,
            self.gpu.objects.warms.load(),
            self.gpu.blend_summary.recounts,
        ]
    }

    fn state(&self) -> State {
        State {
            textures: self.gpu.lent_textures(),
            meshes: self.gpu.lent_meshes(),
            caster_generation: self.gpu.caster_generation(),
            table_updates: self.table_updates(),
            census_bytes: self.context.submission().census().snapshot().total(),
        }
    }

    fn assert_unchanged_since(&self, before: &State) {
        let now = self.state();
        assert!(Arc::ptr_eq(&now.textures, &before.textures));
        assert!(Arc::ptr_eq(&now.meshes, &before.meshes));
        assert_eq!(now.caster_generation, before.caster_generation);
        assert_eq!(now.table_updates, before.table_updates);
        assert_eq!(now.census_bytes, before.census_bytes);
    }
}

/// What a replacement changes in a resident scene.
struct State {
    textures: Arc<[Texture]>,
    meshes: Arc<[LentMesh]>,
    caster_generation: u64,
    table_updates: [usize; 3],
    census_bytes: u128,
}

#[test]
fn a_material_that_samples_two_replaced_textures_binds_both() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut room = Room::new();
    let frame = unlit_room();
    assert_eq!(
        lit_pixels(&room.draw(&frame)),
        0,
        "the emission map is empty"
    );
    room.replace(together(vec![
        on_texture(0, texture(GREEN_565)),
        on_texture(1, mask(true)),
    ]))
    .unwrap();
    let pixels = room.draw(&frame);
    // The old albedo would emit red, and the old emission map nothing.
    assert!(lit_pixels(&pixels) > 0);
    for [red, green, blue, _] in pixels.as_chunks::<4>().0 {
        assert_eq!([*red, *blue], [0, 0]);
        assert!(*green == 0 || *green > 100, "{green}");
    }
}

#[test]
fn a_batch_draws_what_the_same_edits_draw_singly() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let frame = frame_from(pose());
    let mut batched = Room::new();
    let original = batched.draw(&frame);
    batched.replace(together(edits())).unwrap();
    let mut one_by_one = Room::new();
    for edit in edits() {
        one_by_one.replace(edit).unwrap();
    }
    let pixels = batched.draw(&frame);
    assert_ne!(pixels, original);
    assert_eq!(pixels, one_by_one.draw(&frame));
    assert_eq!(
        pixels,
        render_frame(&batched.context, &batched.source, &frame),
        "a scene uploaded with the new contents draws the same"
    );
    let [batch, single] = [&batched, &one_by_one].map(|room| room.gpu.statistics());
    assert_eq!(batch.textures, single.textures);
    assert_eq!(batch.mesh_buffers, single.mesh_buffers);
}

#[test]
fn a_batch_whose_last_mesh_is_refused_changes_nothing() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut room = Room::new();
    let frame = frame_from(pose());
    let pixels = room.draw(&frame);
    let before = room.state();
    let level = square(500).lods()[0].clone();
    let unknown_material = level.with_material_slots(vec![slot(9, 0..6)]).unwrap();
    let mut batch = together(edits());
    batch.meshes.push((
        MeshHandle::from_raw(2),
        SceneMesh::new(vec![unknown_material]).unwrap(),
    ));
    assert!(matches!(
        room.replace(batch),
        Err(DrawError::MeshMaterialReference { mesh: 2, .. })
    ));
    room.assert_unchanged_since(&before);
    assert_eq!(room.draw(&frame), pixels);
}

#[test]
fn a_batch_the_device_cannot_hold_as_a_whole_is_refused_before_any_upload() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut room = Room::new();
    let before = room.state();
    let batch = together(edits());
    let bytes = room
        .prepare(&batch)
        .allocations()
        .merged()
        .validate(&room.context.device().limits())
        .unwrap();
    let full = u64::try_from(before.census_bytes).unwrap() + bytes;
    room.context.submission().census().set_capacity(full - 1);
    assert!(matches!(
        room.replace(batch.clone()),
        Err(DrawError::Memory(_))
    ));
    room.assert_unchanged_since(&before);
    room.context.submission().census().set_capacity(full);
    room.replace(batch).unwrap();
}

#[test]
fn a_batch_of_many_edits_updates_each_table_of_the_whole_scene_once() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut room = Room::new();
    let before = room.table_updates();
    let generation = room.gpu.caster_generation();
    room.replace(together(edits())).unwrap();
    assert_eq!(room.table_updates(), before.map(|count| count + 1));
    assert_eq!(room.gpu.caster_generation(), generation + 1);
}

#[test]
fn a_batch_that_names_an_entry_twice_is_refused() {
    let source = two_squares();
    let refusal = |edit: SceneReplacements| {
        let batch = together(vec![edit.clone(), edit]);
        match PreparedReplacements::new(&source, &batch) {
            Err(DrawError::Replacement(error)) => error,
            other => panic!("expected a refused batch, got {other:?}"),
        }
    };
    assert_eq!(
        refusal(on_texture(1, mask(true))),
        SceneValidationError::DuplicateReplacement {
            resource: "texture",
            handle: 1
        }
    );
    assert_eq!(
        refusal(on_mesh(2, square(500))),
        SceneValidationError::DuplicateReplacement {
            resource: "mesh",
            handle: 2
        }
    );
}

#[test]
fn an_empty_batch_changes_nothing() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut room = Room::new();
    let before = room.state();
    room.replace(SceneReplacements::default()).unwrap();
    room.assert_unchanged_since(&before);
}

#[test]
fn a_batch_returns_the_reservation_each_replaced_entry_held() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut room = Room::new();
    let limits = room.context.device().limits();
    let mut budget = Configuration::new(
        room.context.submission(),
        (),
        AllocationSet::default(),
        &limits,
        AllocationBudget(1 << 30),
    )
    .unwrap();
    let batch = together(edits());
    let mut exchange = |room: &mut Room| {
        let prepared = room.prepare(&batch);
        let admitted = budget
            .reserve_each::<()>(&limits, prepared.allocations().into_sets(), None)
            .unwrap();
        room.replace(batch.clone()).unwrap();
        room.gpu
            .exchange_replaced_reservations(&prepared, ResourceReservations::new(admitted))
    };
    assert!(
        exchange(&mut room).is_empty(),
        "the scene was uploaded without reservations"
    );
    let replaced = exchange(&mut room);
    let [first, second, third, left, right] = replaced.as_slice() else {
        panic!("three textures and two meshes held reservations: {replaced:?}");
    };
    assert!(
        Arc::ptr_eq(left, right),
        "meshes uploaded together share one"
    );
    let bytes: u64 = [first, second, third, left]
        .iter()
        .map(|held| held.bytes(&limits).unwrap())
        .sum();
    assert_eq!(budget.resident_bytes(&limits).unwrap(), 2 * bytes);
    drop(replaced);
    assert_eq!(budget.resident_bytes(&limits).unwrap(), bytes);
}
