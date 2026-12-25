use super::*;

fn vertex(source: &str, entry: &str) -> StageProgram {
    StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(source)),
            entry_point: entry.into(),
            kind: StageKind::Vertex,
        },
        StageDeclarations::default(),
    )
    .unwrap()
}

#[test]
fn reflects_loose_and_struct_inputs_and_skips_builtins() {
    let stage = vertex(
        "struct Inputs { @location(1) uv: vec2<f32>, @location(4) index: u32, } \
         @vertex fn vs(input: Inputs, @location(2) weight: vec3<f32>) -> @builtin(position) vec4<f32> { \
         return vec4<f32>(weight + vec3<f32>(input.uv, f32(input.index)), 1.0); }",
        "vs",
    );
    let inputs = stage.vertex_inputs();
    assert_eq!(inputs.len(), 3);
    assert_eq!(inputs[0].name.as_deref(), Some("uv"));
    assert_eq!(inputs[0].location, 1);
    assert_eq!(inputs[0].kind, VertexInputKind::Float);
    assert_eq!(inputs[1].location, 4);
    assert_eq!(inputs[1].kind, VertexInputKind::Uint);
    assert_eq!(inputs[2].location, 2);
}
