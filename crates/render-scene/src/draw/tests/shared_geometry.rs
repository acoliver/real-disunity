//! Declared levels of one upload with equal bytes are stored once. The byte counters, the budget
//! admission and the memory census all count the stored copy, and a replaced mesh takes away only
//! what no other mesh reads.
use super::*;
use crate::draw::PreparedReplacements;
use crate::draw::mesh_arena::{GpuMesh, MAX_CHUNK_BYTES, MeshArena, Span};
use crate::draw::prepared::{DeclaredLevel, PreparedLod, PreparedMesh};
use crate::object::layout::GeometryLayout;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_plan::{
    AttributeFormat, DeclaredAttribute, DeclaredFormatId, DeclaredVertexFormat, DeclaredVertices,
    SceneReplacements,
};

const STRIDE: u32 = 12;
/// Bytes of a triangle's vertices and of its indices.
const VERTICES: u64 = 36;
const INDICES: u64 = 12;

/// A triangle whose last vertex byte is `last`.
fn level(declared: Option<u16>, last: u8) -> PreparedLod {
    let stride = declared.map_or(GeometryLayout::Static.vertex_stride(), |_| {
        u64::from(STRIDE)
    });
    let mut vertices = vec![7; usize::try_from(3 * stride).unwrap()];
    *vertices.last_mut().unwrap() = last;
    PreparedLod {
        layout: GeometryLayout::Static,
        declared: declared.map(|id| DeclaredLevel { id, stride: STRIDE }),
        vertices,
        indices: [0_u32, 1, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect(),
        transition: None,
        index_count: 3,
        card_whole: true,
    }
}

fn mesh(lods: Vec<PreparedLod>) -> PreparedMesh {
    PreparedMesh { lods }
}

fn mesh_census(context: &GpuContext) -> u64 {
    let census = context.submission().census();
    census.snapshot().get(ResourceClass::Mesh)
}

/// `meshes` uploaded in chunks of `chunk_bytes`, and the bytes the census counts for them.
fn uploaded(
    context: &GpuContext,
    chunk_bytes: u64,
    meshes: &[PreparedMesh],
) -> (Vec<GpuMesh>, u64) {
    let before = mesh_census(context);
    let gpu = MeshArena::new(chunk_bytes)
        .upload(
            context.device(),
            context.submission().census(),
            meshes,
            |mesh, level| u32::try_from(256 * (2 * mesh + level)).ok(),
        )
        .unwrap();
    let bytes = mesh_census(context) - before;
    (gpu, bytes)
}

fn same(a: &Span, b: &Span) -> bool {
    a.buffer() == b.buffer() && a.first() == b.first()
}

#[test]
fn equal_declared_levels_share_a_span_and_keep_their_own_unpack_slots() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let meshes = [
        mesh(vec![level(Some(0), 7)]),
        mesh(vec![level(Some(0), 7), level(Some(0), 7)]),
        mesh(vec![level(Some(0), 8)]),
    ];
    for chunk_bytes in [1, MAX_CHUNK_BYTES] {
        let (gpu, bytes) = uploaded(&context, chunk_bytes, &meshes);
        let first = &gpu[0].lods[0];
        for twin in &gpu[1].lods {
            assert!(same(&first.vertices, &twin.vertices), "{chunk_bytes}");
            assert!(same(&first.indices, &twin.indices), "{chunk_bytes}");
        }
        let other = &gpu[2].lods[0];
        assert!(
            !same(&first.vertices, &other.vertices),
            "one byte differs, chunks of {chunk_bytes}"
        );
        assert!(same(&first.indices, &other.indices), "{chunk_bytes}");
        let offsets: Vec<u32> = gpu
            .iter()
            .flat_map(|mesh| &mesh.lods)
            .map(|lod| lod.declared.unwrap().unpack_offset)
            .collect();
        assert_eq!(offsets, [0, 512, 768, 1024]);
        assert_eq!(
            bytes,
            2 * VERTICES + INDICES,
            "each distinct stream is stored once, chunks of {chunk_bytes}"
        );
    }
}

#[test]
fn equal_bytes_in_two_declared_formats_stay_in_their_own_pools() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let meshes = [mesh(vec![level(Some(0), 7)]), mesh(vec![level(Some(1), 7)])];
    let (gpu, bytes) = uploaded(&context, MAX_CHUNK_BYTES, &meshes);
    let [a, b] = [&gpu[0].lods[0], &gpu[1].lods[0]];
    assert_ne!(a.vertices.buffer(), b.vertices.buffer());
    assert_eq!(
        [a, b].map(|lod| lod.declared.unwrap().format),
        [0, 1],
        "each level keeps its format"
    );
    assert!(same(&a.indices, &b.indices), "indices have one format");
    assert_eq!(bytes, 2 * VERTICES + INDICES);
}

#[test]
fn engine_levels_keep_a_span_each() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let meshes = [
        mesh(vec![level(None, 7)]),
        mesh(vec![level(None, 7)]),
        mesh(vec![level(Some(0), 7)]),
    ];
    let (gpu, bytes) = uploaded(&context, MAX_CHUNK_BYTES, &meshes);
    let [a, b, declared] = [0, 1, 2].map(|index| &gpu[index].lods[0]);
    assert!(!same(&a.vertices, &b.vertices));
    assert!(!same(&a.indices, &b.indices));
    assert!(!same(&a.indices, &declared.indices));
    let engine = 3 * GeometryLayout::Static.vertex_stride() + INDICES;
    assert_eq!(bytes, 2 * engine + VERTICES + INDICES);
}

/// A declared triangle reaching `half` metres. Every size has the same indices.
fn triangle(half: f32) -> SceneMesh {
    let bytes: Vec<u8> = [[-half, -half, 0.0], [half, -half, 0.0], [0.0, half, 0.0]]
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    SceneMesh::new(vec![SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: bytes.into(),
            unpack: None,
        },
        vec![0, 1, 2].into(),
        ([-1_000, -1_000, 0], [1_000, 1_000, 0]),
    )])
    .unwrap()
}

/// A placed engine card as mesh 0, then `declared`, which nothing places.
fn scene_with(declared: Vec<SceneMesh>) -> RenderScene {
    let mut meshes = vec![card(None)];
    meshes.extend(declared);
    let format = DeclaredVertexFormat {
        name: "position".into(),
        skinned: false,
        stride: STRIDE,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    };
    let card = SceneObject::new(
        identity(),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    RenderScene::new(SceneParts {
        resources: SceneResources::new(
            vec![white_texture()],
            vec![material(SceneAlphaMode::Opaque, false)],
        )
        .unwrap(),
        geometry: SceneGeometry::new(meshes, vec![card])
            .and_then(|geometry| geometry.with_declared_formats(vec![format]))
            .unwrap(),
        terrain: None,
        effects: Some(effects()),
    })
    .unwrap()
}

/// The bytes of the engine card, which every scene here holds.
fn card_bytes() -> u64 {
    4 * crate::geometry::VERTEX_STRIDE + 6 * 4
}

/// A resident scene, and the mesh bytes the census counted before it was uploaded.
struct Resident {
    context: GpuContext,
    pipelines: ScenePipelines,
    source: RenderScene,
    gpu: SceneGpu,
    before: u64,
}

impl Resident {
    fn new(declared: Vec<SceneMesh>) -> Self {
        let context = context();
        let source = scene_with(declared);
        let pipelines =
            ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1))
                .unwrap();
        let before = mesh_census(&context);
        let gpu =
            upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
        Self {
            context,
            pipelines,
            source,
            gpu,
            before,
        }
    }

    fn replace(&mut self, meshes: Vec<(u32, SceneMesh)>) {
        let replacements = SceneReplacements {
            meshes: meshes
                .into_iter()
                .map(|(index, mesh)| (MeshHandle::from_raw(index), mesh))
                .collect(),
            ..SceneReplacements::default()
        };
        let prepared = PreparedReplacements::new(&self.source, &replacements).unwrap();
        self.gpu
            .replace_resources_prepared(
                self.context.device(),
                self.context.submission(),
                &self.pipelines,
                &prepared,
            )
            .unwrap();
    }

    /// The declared bytes resident now, and the bytes uploaded since the last call.
    fn take_bytes(&mut self) -> [u64; 2] {
        let meshes = self.gpu.take_statistics().mesh_buffers;
        [meshes.resident_bytes - card_bytes(), meshes.uploaded_bytes]
    }

    /// The declared bytes the census counts once finished work has been collected.
    fn collected_census(&mut self) -> u64 {
        let submission = self.context.submission();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        submission
            .await_completion_record(
                self.context.device(),
                submission.submitted_serial(),
                deadline,
            )
            .unwrap();
        self.gpu
            .collect_completed_resources(submission.completed_serial());
        mesh_census(&self.context) - self.before - card_bytes()
    }
}

#[test]
fn admission_the_counters_and_the_census_count_a_shared_stream_once() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut resident = Resident::new(vec![triangle(1.0), triangle(1.0), triangle(0.5)]);
    let declared = 2 * VERTICES + INDICES;
    let prepared = super::super::PreparedScene::new(&resident.source).unwrap();
    let admitted = prepared
        .resident_allocations()
        .meshes
        .validate(&resident.context.device().limits())
        .unwrap();
    assert_eq!(admitted, card_bytes() + declared, "admission");
    assert_eq!(resident.collected_census(), declared, "census");
    assert_eq!(
        resident.take_bytes(),
        [declared, card_bytes() + declared],
        "resident and uploaded bytes"
    );
}

#[test]
fn a_shared_stream_stays_counted_until_its_last_mesh_is_replaced() {
    let _session = crate::test_support::SceneTestSession::acquire();
    // Meshes 1 and 2 share vertices. All three share indices.
    let mut resident = Resident::new(vec![triangle(1.0), triangle(1.0), triangle(0.5)]);
    resident.take_bytes();
    let own = VERTICES + INDICES;
    for (index, kept, own_meshes, case) in [
        (
            1,
            2 * VERTICES + INDICES,
            1,
            "mesh 2 still reads the shared vertices",
        ),
        (
            1,
            2 * VERTICES + INDICES,
            1,
            "mesh 1 gives back only its own streams",
        ),
        (
            2,
            VERTICES + INDICES,
            2,
            "the shared vertices go, mesh 3 reads the indices",
        ),
        (3, 0, 3, "nothing reads the first upload"),
    ] {
        resident.replace(vec![(index, triangle(0.25))]);
        let expected = kept + own_meshes * own;
        assert_eq!(resident.take_bytes(), [expected, own], "{case}");
        assert!(
            resident.collected_census() >= expected,
            "the census is never lower: {case}"
        );
    }
}

#[test]
fn a_batch_of_equal_replacements_uploads_and_counts_one_copy() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut resident = Resident::new(vec![triangle(1.0), triangle(0.5)]);
    resident.take_bytes();
    resident.replace(vec![(1, triangle(0.25)), (2, triangle(0.25))]);
    let [first, second] = [1, 2].map(|index| &resident.gpu.meshes[index].lods[0]);
    assert!(same(&first.vertices, &second.vertices));
    assert!(same(&first.indices, &second.indices));
    let own = VERTICES + INDICES;
    assert_eq!(resident.take_bytes(), [own, own]);
}
