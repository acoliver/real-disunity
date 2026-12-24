use std::sync::Arc;

use worldrunner_render_program::constants::{BlockError, ReflectedBlock};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};

const WGSL: &str = r"
struct Inner { value: vec3<f32>, matrix: mat3x3<f32> }
struct Record { transform: mat4x4<f32>, color: vec4<f32>, id: u32 }
struct Uniforms { head: u32, inner: Inner, items: array<Inner, 2>, matrix: mat4x4<f32> }
struct Records { records: array<Record> }
@group(0) @binding(0) var<uniform> params: Uniforms;
@group(0) @binding(1) var<storage, read> data: Records;
@compute @workgroup_size(1) fn main() {
    let x = params.head + data.records[0].id;
}
";

fn stage(source: &str) -> StageProgram {
    StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(source)),
            entry_point: "main".to_owned(),
            kind: StageKind::Compute,
        },
        StageDeclarations::default(),
    )
    .unwrap()
}

#[test]
fn reflected_resolves_nested_array_and_matrix_layouts() {
    let stage = stage(WGSL);
    let block = ReflectedBlock::new(&stage, "params").unwrap();
    let module = stage.naga_module();
    let global = module
        .global_variables
        .iter()
        .find(|(_, g)| g.name.as_deref() == Some("params"))
        .unwrap()
        .1;
    let naga::TypeInner::Struct { members, span } = &module.types[global.ty].inner else {
        panic!()
    };
    assert_eq!(block.bytes().len(), *span as usize);
    let inner_offset = members
        .iter()
        .find(|m| m.name.as_deref() == Some("inner"))
        .unwrap()
        .offset as usize;
    assert_eq!(block.field("inner.value").unwrap().offset, inner_offset);
    assert!(
        block.field("items[1].matrix").unwrap().offset
            > block.field("items[0].matrix").unwrap().offset
    );
    let matrix = block.field("inner.matrix").unwrap();
    assert_eq!(matrix.words, 12);
    assert_eq!(matrix.offset, inner_offset + 16);
    assert_eq!(block.field("matrix").unwrap().words, 16);
}

#[test]
fn reflected_rejects_invalid_paths_with_block_and_path() {
    let stage = stage(WGSL);
    let block = ReflectedBlock::new(&stage, "params").unwrap();
    assert!(block.field("items[0]").unwrap().words > 0);
    assert_eq!(block.array_len("items"), Some(2));
    assert!(
        ReflectedBlock::new(&stage, "data")
            .unwrap()
            .field("records")
            .is_err()
    );
    for path in [
        "inner.absent",
        "items[2].value",
        "inner[0]",
        "items[0].value[0]",
        "items[x].value",
    ] {
        let error = block.field(path).unwrap_err().to_string();
        assert!(error.contains("params"), "{path}: {error}");
        assert!(error.contains(path), "{path}: {error}");
    }
}

#[test]
fn reflected_writes_exact_word_count_and_supports_shifted_record_fields() {
    let stage = stage(WGSL);
    let records = ReflectedBlock::record(&stage, "data").unwrap();
    let stride = records.stride();
    let global = stage
        .naga_module()
        .global_variables
        .iter()
        .find(|(_, value)| value.name.as_deref() == Some("data"))
        .unwrap()
        .1;
    let naga::TypeInner::Struct { members, .. } = &stage.naga_module().types[global.ty].inner
    else {
        panic!()
    };
    let array_type = members
        .iter()
        .find(|member| member.name.as_deref() == Some("records"))
        .unwrap()
        .ty;
    let naga::TypeInner::Array {
        stride: naga_stride,
        ..
    } = stage.naga_module().types[array_type].inner
    else {
        panic!()
    };
    assert_eq!(stride, naga_stride as usize);
    assert_eq!(records.field("transform").unwrap().words, 16);
    let field = records.field("id").unwrap().shifted(2 * stride);
    assert_eq!(
        field.offset,
        2 * stride + records.field("id").unwrap().offset
    );
    let mut bytes = vec![0; field.offset + 4];
    assert!(matches!(
        field.put(&mut bytes, &[1, 2]),
        Err(BlockError::WrongWordCount { .. })
    ));
    field.put(&mut bytes, &[7]).unwrap();
    assert_eq!(&bytes[field.offset..field.offset + 4], &7u32.to_ne_bytes());
}

#[test]
fn reflected_supports_scalar_vector_set_get_and_float_values() {
    let stage = stage(WGSL);
    let mut block = ReflectedBlock::new(&stage, "params").unwrap();
    block.set("head", &[12]).unwrap();
    assert_eq!(block.get("head").unwrap(), vec![12]);
    block.floats("inner.value", &[1.0, 2.0, 3.0]).unwrap();
    assert!(block.has("inner.value"));
}
