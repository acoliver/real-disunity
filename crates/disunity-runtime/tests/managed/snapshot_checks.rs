//! Assertions over snapshots from the same host that loads the managed test slice.
use std::ffi::{CStr, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use worldrunner_disunity_runtime::{DisunityHost, HostError};
use worldrunner_world_simulation::graphics::{
    DrawTopology, GraphicsSnapshot, MaterialId, OffscreenWork, PropertyValue, RendererListDesc,
    ShaderProperties,
};

pub(super) struct Checks {
    pub host: DisunityHost,
    previous: Option<GraphicsSnapshot>,
    frame: Option<GraphicsSnapshot>,
}

impl Checks {
    pub fn new(host: DisunityHost) -> Self {
        Self {
            host,
            previous: None,
            frame: None,
        }
    }

    fn check(&mut self, name: &str, a: u64, b: u64) {
        match name {
            "load" => self
                .host
                .run_slice(Path::new("graphics-checkpoint"))
                .unwrap(),
            "unload" => {
                self.frame = None;
                self.host.unload_slice().unwrap();
                assert!(matches!(
                    self.host.graphics_snapshot(),
                    Err(HostError::NoWorld)
                ));
            }
            "capture" => {
                self.frame = None;
                self.frame = Some(self.host.graphics_snapshot().unwrap());
            }
            "remember" => self.previous.clone_from(&self.frame),
            "same-arrays" => {
                let previous = properties(self.previous.as_ref().unwrap());
                let current = properties(self.frame.as_ref().unwrap());
                assert_array_lists(&current.vector_arrays, &previous.vector_arrays);
                assert_array_lists(&current.matrix_arrays, &previous.matrix_arrays);
            }
            _ => assert_frame(self.frame.as_ref().expect("captured frame"), name, a, b),
        }
    }
}

pub(super) unsafe extern "C" fn checkpoint(
    context: *mut c_void,
    name: *const c_char,
    a: u64,
    b: u64,
) -> i32 {
    // SAFETY: the test driver supplies its live context and the managed caller lends a C string.
    let (checks, name) = unsafe { (&mut *context.cast::<Checks>(), CStr::from_ptr(name)) };
    match catch_unwind(AssertUnwindSafe(|| {
        let name = name.to_str().unwrap();
        checks.check(name, a, b);
    })) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

fn properties(frame: &GraphicsSnapshot) -> &ShaderProperties {
    &(*frame.global)
        .as_ref()
        .expect("replay start state")
        .properties
}

fn assert_array_lists<const N: usize>(
    actual: &[(String, Vec<[f32; N]>)],
    expected: &[(String, Vec<[f32; N]>)],
) {
    assert_eq!(actual.len(), expected.len());
    for pair in actual.windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "array names are not strictly increasing: {:?}, {:?}",
            pair[0].0,
            pair[1].0
        );
    }
    for ((actual_name, actual), (expected_name, expected)) in actual.iter().zip(expected) {
        assert_eq!(actual_name, expected_name);
        assert_array_bits(actual_name, actual.as_flattened(), expected.as_flattened());
    }
}

fn assert_array_bits(name: &str, actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len(), "{name}: component count");
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        assert_eq!(
            actual.to_bits(),
            expected.to_bits(),
            "{name}: component {index} bits"
        );
    }
}

fn assert_named_array<const N: usize>(
    entries: &[(String, Vec<[f32; N]>)],
    name: &str,
    expected: Option<&[f32]>,
) {
    let mut matches = entries.iter().filter(|(key, _)| key == name);
    let first = matches.next();
    assert_eq!(
        usize::from(first.is_some()) + matches.count(),
        usize::from(expected.is_some()),
        "{name}: array entry count"
    );
    if let (Some((_, actual)), Some(expected)) = (first, expected) {
        assert_array_bits(name, actual.as_flattened(), expected);
    }
}

fn assert_vectors(frame: &GraphicsSnapshot, name: &str, expected: Option<&[f32]>) {
    assert_named_array(&properties(frame).vector_arrays, name, expected);
}

fn assert_matrices(frame: &GraphicsSnapshot, name: &str, expected: Option<&[f32]>) {
    assert_named_array(&properties(frame).matrix_arrays, name, expected);
}

fn numbered_vectors(count: usize, base: f32) -> Vec<f32> {
    (0..count)
        .flat_map(|i| {
            let n = base + i as f32;
            [n, n + 0.25, -n, 1.]
        })
        .collect()
}

fn numbered_matrices(count: usize, base: f32) -> Vec<f32> {
    (0..count)
        .flat_map(|i| {
            (0..4).flat_map(move |column| {
                (0..4).map(move |row| base + (100 * i + 10 * row + column) as f32)
            })
        })
        .collect()
}

fn ordered_arrays(frame: &GraphicsSnapshot, vector: (&str, &[f32]), matrix: (&str, &[f32])) {
    use OffscreenWork::SetGlobal;
    use PropertyValue::{MatrixArray, VectorArray};

    let entries: Vec<_> = frame
        .work
        .iter()
        .filter(|work| match work {
            SetGlobal(VectorArray(name, _)) => name == vector.0,
            SetGlobal(MatrixArray(name, _)) => name == matrix.0,
            _ => false,
        })
        .collect();
    let [
        SetGlobal(VectorArray(_, v_value)),
        SetGlobal(MatrixArray(_, m_value)),
    ] = entries.as_slice()
    else {
        panic!(
            "expected one {} vector array followed by one {} matrix array: {entries:?}",
            vector.0, matrix.0
        )
    };
    assert_array_bits(vector.0, v_value.as_flattened(), vector.1);
    assert_array_bits(matrix.0, m_value.as_flattened(), matrix.1);
    assert!(matches!(
        frame.work.last(),
        Some(OffscreenWork::ReleaseTemporary { .. })
    ));
}

fn assert_frame(frame: &GraphicsSnapshot, name: &str, a: u64, b: u64) {
    match name {
        "static-arrays" => {
            ordered_arrays(
                frame,
                ("_GaVec", &numbered_vectors(3, 1.)),
                ("_GaMat", &numbered_matrices(2, 1.)),
            );
            assert_vectors(frame, "_GaVec", None);
            assert_matrices(frame, "_GaMat", None);
        }
        "shorter-array" => assert_vectors(frame, "_GaVec", Some(&numbered_vectors(1, 50.))),
        "copied-arrays" | "validated-arrays" => {
            assert_vectors(frame, "_GaCopyVec", Some(&numbered_vectors(2, 7.)));
            assert_matrices(frame, "_GaCopyMat", Some(&numbered_matrices(2, 7.)));
            if name == "validated-arrays" {
                assert_vectors(frame, "_GaMax", Some(&numbered_vectors(1023, 1.)));
                assert_matrices(frame, &"n".repeat(256), Some(&numbered_matrices(1, 1.)));
            }
        }
        "command-arrays" => {
            let expected = numbered_vectors(3, 2.);
            ordered_arrays(
                frame,
                ("_GaCbVec", &expected),
                ("_GaCbMat", &numbered_matrices(2, 2.)),
            );
            assert_vectors(frame, "_GaCbVec", Some(&expected));
        }
        "array-counts" => {
            let p = properties(frame);
            assert_eq!(
                (
                    p.vector_arrays.len() as u64 + a,
                    p.matrix_arrays.len() as u64 + b
                ),
                (1024, 1024)
            );
        }
        "full-arrays" => assert_full(frame, a, b),
        "unregistered-sentinels" => assert_sentinels(frame, "_GaUnreg", 12.),
        "capacity-sentinels" => assert_sentinels(frame, "_GaKept", 21.),
        "reloaded-arrays" => {
            assert_sentinels(frame, "_GaPre", 8.);
            assert_vectors(frame, "_GaMaterialVec", None);
        }
        "mesh-arrays" => assert_mesh_arrays(frame, a != 0),
        "submitted-array" => assert_vectors(frame, "_RvCxVA", Some(&[1., 2., 3., 4.])),
        "persistent-arrays" => {
            assert_vectors(frame, "_PgVecs", Some(&[1., 2., 3., 4., 5., 6., 7., 8.]));
            assert_matrices(
                frame,
                "_PgMats",
                Some(&(1..=16).map(|n| n as f32).collect::<Vec<_>>()),
            );
        }
        "interleaved-work" => assert_interleaved_work(frame, a, b),
        "drained-work" => assert!(frame.work.is_empty()),
        "_Properties" | "_Late" | "_Shared" | "_Gone" | "_Managed" => {
            assert_materials(frame, name, a, b);
        }
        _ => panic!("unknown snapshot checkpoint {name}"),
    }
}

fn assert_sentinels(frame: &GraphicsSnapshot, prefix: &str, base: f32) {
    assert_vectors(
        frame,
        &format!("{prefix}Vec"),
        Some(&numbered_vectors(2, base)),
    );
    assert_matrices(
        frame,
        &format!("{prefix}Mat"),
        Some(&numbered_matrices(2, base)),
    );
}

fn assert_full(frame: &GraphicsSnapshot, a: u64, b: u64) {
    let p = properties(frame);
    assert_eq!((p.vector_arrays.len(), p.matrix_arrays.len()), (1024, 1024));
    assert_vectors(frame, &format!("_GaFillV{a:04}"), None);
    assert_matrices(frame, &format!("_GaFillM{b:04}"), None);
    assert_vectors(frame, "_GaOverVec", None);
    assert_matrices(frame, "_GaOverMat", None);
    assert_sentinels(frame, "_GaKept", 21.);
}

fn assert_mesh_arrays(frame: &GraphicsSnapshot, late: bool) {
    assert_vectors(
        frame,
        "_MaStaticVec",
        Some(&[11., 12., 13., 14., 15., 16., 17., 18.]),
    );
    assert_matrices(frame, "_MaStaticMat", Some(&numbered_matrices(1, 700.)));
    assert_vectors(frame, "_MaLateVec", late.then_some(&[21., 22., 23., 24.]));
    assert_vectors(frame, "_MaVec", Some(&[0.5, -1., 2., -3., 7., 0., 0., 1.]));
    assert_matrices(frame, "_MaMat", Some(&numbered_matrices(1, 500.)));
}

fn assert_materials(frame: &GraphicsSnapshot, name: &str, material: u64, buffer: u64) {
    let bindings = &frame.materials[&MaterialId::from_bits(material)].buffers;
    let count = frame
        .materials
        .values()
        .flat_map(|value| &value.buffers)
        .filter(|(key, _)| key == name)
        .count();
    let bound = bindings
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, id)| *id);
    if buffer == 0 {
        assert!(bound.is_none(), "unexpected binding {name}");
        assert_eq!(count, 0, "unexpected {name} in the snapshot materials");
        assert!(frame.compute_buffers.is_empty());
        return;
    }
    let buffer = worldrunner_world_simulation::graphics::ComputeBufferId::from_bits(buffer);
    assert_eq!(bound, Some(buffer), "material binding {name}");
    assert_eq!(count, 1, "{name} is bound on exactly one material");
    assert_eq!(
        frame.compute_buffers.len(),
        1,
        "the shared buffer is included once"
    );
    assert_eq!(
        frame.compute_buffers[&buffer].contents.as_slice(),
        &[
            0xA1, 0xB2, 0xC3, 0xD4, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA,
            0xBB, 0xCC,
        ]
    );
}

fn assert_interleaved_work(frame: &GraphicsSnapshot, mesh: u64, buffer: u64) {
    use OffscreenWork::*;
    let [
        DrawProcedural {
            material,
            pass: 0,
            topology: DrawTopology::TriangleList,
            vertex_count: 3,
            instance_count: 4,
            ..
        },
        Cull { id: cull, .. },
        CreateRendererList {
            id,
            desc:
                RendererListDesc::Draw {
                    cull: list_cull,
                    pass_tags,
                    ..
                },
        },
        DrawRendererList { list: first },
        batch_a,
        SetGlobalKeyword {
            name,
            enabled: true,
        },
        DrawRendererList { list: second },
        batch_b,
    ] = frame.work.as_slice()
    else {
        panic!(
            "expected interleaved typed graphics work, got {:?}",
            frame.work
        );
    };
    assert_eq!(cull, list_cull);
    assert_eq!(id, first);
    assert_eq!(id, second);
    assert_eq!(name, "TYPED_BATCH_MARKER");
    assert_eq!(pass_tags, &["UniversalForward", "SRPDefaultUnlit"]);
    for work in [batch_a, batch_b] {
        let DrawMeshBatch {
            mesh: held,
            material: batch_material,
            submesh: 0,
            pass: -1,
            batch,
        } = work
        else {
            panic!("expected a mesh batch, got {work:?}");
        };
        assert_eq!(*held, mesh);
        assert_eq!(batch_material, material);
        assert_eq!(
            (batch.layer, batch.split_visibility_mask, batch.flags),
            (7, 3, 2)
        );
        assert_eq!(
            (batch.list, batch.buffer.to_bits(), batch.offset, batch.size),
            (*id, buffer, 0, 256)
        );
        assert_eq!(batch.visible, [7]);
        assert_eq!(batch.pass_tags[..], pass_tags[..]);
        assert_eq!(
            batch.metadata[..],
            [
                ("unity_ObjectToWorld".into(), 0x8000_0060),
                ("_Color".into(), 0x8000_0200)
            ]
        );
        assert_eq!(frame.compute_buffers[&batch.buffer].contents.len(), 256);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_world_simulation::graphics::GlobalShaderState;

    fn array_frame(properties: ShaderProperties) -> GraphicsSnapshot {
        GraphicsSnapshot {
            global: Some(GlobalShaderState {
                keywords: Vec::new(),
                properties,
                generation: 0,
            })
            .into(),
            ..GraphicsSnapshot::default()
        }
    }

    #[test]
    #[should_panic(expected = "_GaVec: array entry count")]
    fn shorter_array_rejects_a_stale_duplicate_name() {
        let frame = array_frame(ShaderProperties {
            vector_arrays: vec![
                ("_GaVec".into(), vec![[50., 50.25, -50., 1.]]),
                (
                    "_GaVec".into(),
                    vec![
                        [1., 1.25, -1., 1.],
                        [2., 2.25, -2., 1.],
                        [3., 3.25, -3., 1.],
                    ],
                ),
            ],
            ..ShaderProperties::default()
        });
        assert_frame(&frame, "shorter-array", 0, 0);
    }

    #[test]
    #[should_panic(expected = "_MaVec: component 5 bits")]
    fn mesh_global_array_rejects_a_signed_zero_change() {
        let frame = array_frame(ShaderProperties {
            vector_arrays: vec![
                (
                    "_MaStaticVec".into(),
                    vec![[11., 12., 13., 14.], [15., 16., 17., 18.]],
                ),
                (
                    "_MaVec".into(),
                    vec![[0.5, -1., 2., -3.], [7., -0.0, 0., 1.]],
                ),
            ],
            matrix_arrays: vec![
                (
                    "_MaMat".into(),
                    vec![numbered_matrices(1, 500.).try_into().unwrap()],
                ),
                (
                    "_MaStaticMat".into(),
                    vec![numbered_matrices(1, 700.).try_into().unwrap()],
                ),
            ],
            ..ShaderProperties::default()
        });
        assert_frame(&frame, "mesh-arrays", 0, 0);
    }

    fn assert_ordered_zeroes(vector: [f32; 4], matrix: [f32; 16]) {
        let frame = GraphicsSnapshot {
            work: vec![
                OffscreenWork::SetGlobal(PropertyValue::VectorArray("vector".into(), vec![vector])),
                OffscreenWork::SetGlobal(PropertyValue::MatrixArray("matrix".into(), vec![matrix])),
                OffscreenWork::ReleaseTemporary { name_id: 0 },
            ]
            .into(),
            ..GraphicsSnapshot::default()
        };
        ordered_arrays(&frame, ("vector", &[0.; 4]), ("matrix", &[0.; 16]));
    }

    #[test]
    #[should_panic(expected = "vector: component 0 bits")]
    fn ordered_vector_array_rejects_a_signed_zero_change() {
        assert_ordered_zeroes([-0.0, 0., 0., 0.], [0.; 16]);
    }

    #[test]
    #[should_panic(expected = "matrix: component 15 bits")]
    fn ordered_matrix_array_rejects_a_signed_zero_change() {
        let mut matrix = [0.; 16];
        matrix[15] = -0.0;
        assert_ordered_zeroes([0.; 4], matrix);
    }
}
