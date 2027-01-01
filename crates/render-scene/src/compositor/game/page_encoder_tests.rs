use super::super::test_rig::{self, Rig};
use super::*;
use worldrunner_render_program::binding::BindingSource;
use worldrunner_render_program::module::{StageDeclarations, StageKind, StageModule, StageSource};

const WGSL: &str = r"
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var first: texture_storage_2d<rg32uint, write>;
@group(0) @binding(2) var second: texture_storage_2d<rgba32uint, write>;
@compute @workgroup_size(1) fn encode(@builtin(global_invocation_id) id: vec3<u32>) {
    let value = u32(textureLoad(source, vec2<i32>(id.xy), 0).r * 255.0);
    textureStore(first, vec2<i32>(id.xy), vec4<u32>(value));
    textureStore(second, vec2<i32>(id.xy), vec4<u32>(value + 12u));
}";

fn stage() -> StageProgram {
    let module = StageModule {
        source: StageSource::Wgsl(WGSL.into()),
        entry_point: "encode".to_owned(),
        kind: StageKind::Compute,
    };
    StageProgram::new(module, StageDeclarations::default())
        .unwrap()
        .with_reflected_resources(|name, kind| {
            let semantic = match name {
                "source" => "terrain.input",
                "first" => "terrain.bc4",
                "second" => "terrain.bc5",
                other => return Err(format!("unexpected encoder binding {other}")),
            };
            Ok((BindingSource::Engine(EngineSemantic::named(semantic)), kind))
        })
        .unwrap()
}

fn spec(stage: StageProgram) -> PageEncoderSpec {
    PageEncoderSpec {
        stage,
        source_semantic: "terrain.input",
        workgroup_size: [1, 1],
        mips: vec![PageEncoderMip {
            source_target: "page source",
            constants: Vec::new(),
        }],
        outputs: vec![
            PageEncoderOutput {
                binding: "terrain.bc4",
                target: "bc4",
            },
            PageEncoderOutput {
                binding: "terrain.bc5",
                target: "bc5",
            },
        ],
    }
}

#[test]
fn reflected_encoder_outputs_are_named_by_their_game_semantics() {
    let config = spec(stage());
    assert_eq!(
        binding(&config, "terrain.bc4", "bc4").unwrap(),
        BindingAddress { set: 0, binding: 1 }
    );
    assert_eq!(
        binding(&config, "terrain.bc5", "bc5").unwrap(),
        BindingAddress { set: 0, binding: 2 }
    );
}

#[test]
fn missing_reflected_output_binding_is_rejected_by_name() {
    let config = spec(stage());
    assert!(matches!(
        binding(&config, "absent.storage", "missing target"),
        Err(PageEncoderError::MissingBinding {
            target: "missing target",
            binding: "absent.storage"
        })
    ));
}

#[test]
fn uncompressed_destination_is_rejected_with_its_target_name() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[test_rig::kept_target()]);
    let mut runtime = runtime(&rig);
    let mut config = spec(stage());
    config.outputs = vec![PageEncoderOutput {
        binding: "terrain.bc4",
        target: "frame start kept",
    }];
    assert!(matches!(
        PageEncoder::build(&mut runtime, &rig.targets, vec![config]),
        Err(PageEncoderError::DestinationFormat {
            target: "frame start kept",
            ..
        })
    ));
}

#[test]
fn page_layer_and_mip_ranges_are_refused_with_target_names() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[test_rig::kept_target()]);
    let texture = rig.targets.texture("frame start kept").unwrap();
    assert!(matches!(
        validate_output_level("frame start kept", &texture, 0, 2),
        Err(PageEncoderError::PageOutsideTarget {
            target: "frame start kept",
            layer: 2
        })
    ));
    assert!(matches!(
        validate_output_level("frame start kept", &texture, 1, 0),
        Err(PageEncoderError::MipOutsideTarget {
            target: "frame start kept",
            mip: 1
        })
    ));
}

fn runtime(rig: &Rig) -> worldrunner_render_program::runtime::ProgramRuntime {
    worldrunner_render_program::runtime::ProgramRuntime::new(
        rig.context.device().clone(),
        rig.context.submission().clone(),
        worldrunner_render_gpu::configuration::AllocationBudget(1 << 20),
    )
}
