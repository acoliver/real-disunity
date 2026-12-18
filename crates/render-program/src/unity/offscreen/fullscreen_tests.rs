use rustc_hash::FxHashMap;
use std::sync::Arc;

use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_gpu::submission::{FrameOwner, SubmissionAuthority};
use worldrunner_render_post::contracts::{CheckedBindings, ResourceRegistry};

use super::finish::Finish;
use super::tracker::Tracker;
use crate::module::{StageDeclarations, StageKind, StageModule, StageProgram, StageSource};
use crate::packet::TargetSignature;
use crate::program::GraphicsProgram;
use crate::runtime::ProgramRuntime;
use crate::state::RenderState;

fn program(runtime: &ProgramRuntime, color: &str) -> GraphicsProgram {
    let source = StageSource::Wgsl(Arc::from(format!(
        "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {{
            return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
        }}
        @fragment fn fs() -> @location(0) vec4f {{ return vec4f({color}); }}"
    )));
    let stage = |entry: &str, kind| {
        StageProgram::new(
            StageModule {
                source: source.clone(),
                entry_point: entry.to_owned(),
                kind,
            },
            StageDeclarations::default(),
        )
        .unwrap()
    };
    runtime
        .graphics_program(
            &stage("vs", StageKind::Vertex),
            &stage("fs", StageKind::Fragment),
        )
        .unwrap()
}

#[test]
fn fullscreen_pipeline_reuses_exact_requests_and_separates_programs_and_layouts() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    let owner = FrameOwner::new((), &authority);
    let mut runtime = ProgramRuntime::new(device.clone(), authority, AllocationBudget(1 << 20));
    let red = program(&runtime, "1.0, 0.0, 0.0, 1.0");
    let blue = program(&runtime, "0.0, 0.0, 1.0, 1.0");
    let mut tracker = Tracker::new(owner.lease());
    let group = || CheckedBindings::build(&device, &ResourceRegistry::default(), &[]).unwrap();
    let mut pipelines = FxHashMap::default();
    let mut fingerprints = super::finish_cache::PipelineFingerprints::default();
    let mut cache = super::finish_cache::FinishCache::default();
    let mut finish = Finish {
        metrics: None,
        runtime: &mut runtime,
        tracker: &mut tracker,
        pipelines: &mut pipelines,
        fingerprints: &mut fingerprints,
        constants: Vec::new(),
        cache: &mut cache,
    };
    let state = RenderState::fullscreen();
    let signature = TargetSignature::new(&[wgpu::TextureFormat::Rgba8Unorm], None, 1).unwrap();
    let mut pipeline = |program, groups: &[CheckedBindings]| {
        finish
            .fullscreen_pipeline(program, (&state, signature), &[], groups)
            .unwrap()
    };
    let first = pipeline(&red, &[group()]);
    let repeated = pipeline(&red, &[group()]);
    let different_program = pipeline(&blue, &[group()]);
    let different_layout = pipeline(&red, &[]);
    assert_eq!(first, repeated, "equal layouts need only one pipeline");
    assert_ne!(first, different_program);
    assert_ne!(first, different_layout);
    assert_eq!(runtime.stats().pipelines_built, 3);
    assert_eq!(runtime.stats().modules_built, 2);
}
