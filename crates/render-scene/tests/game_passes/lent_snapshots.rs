//! A prepared draw samples a frame snapshot its pass declares, without mapping the binding.
use super::common::FixedPassSourceExt;
use super::draw_admission::{
    FEATURE, SEMANTIC, assert_refusal, float_binding, fullscreen_draw, prepare_at,
};
use super::fixture::{Rig, SIZE, quad_scene};
use super::snapshot_game::{read_texels, texel};
use super::snapshots::{COVERED, UNCOVERED, plane_depth};
use std::sync::Arc;
use worldrunner_render_post::{
    FrameConfig, FrameError, FrameFeature, FrameState, GameFeatureId, GamePassId, PassEntry,
    PassSlot,
};
use worldrunner_render_program::{binding::EngineSemantic, runtime::Import};
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameFeatureFactory, GamePassSpec, GamePasses, SnapshotReads,
    TargetDeclaration, TargetExtent,
};
use worldrunner_render_scene::{test_support::SceneTestSession, wgpu};

const DEVICE_DEPTH: SnapshotReads = SnapshotReads {
    device_depth: true,
    ..SnapshotReads::NONE
};
const PROBES: [&str; 2] = ["lent snapshot probe", "second lent snapshot probe"];
const COPY: &str = "
@group(0) @binding(0) var source: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(source, vec2<i32>(p.xy), 0).r, 0.0, 0.0, 1.0);
}";

const fn probe_pass(index: u32) -> GamePassId {
    GamePassId {
        feature: GameFeatureId::new("lent-snapshots"),
        pass: "probe",
        index,
    }
}

/// Draws the device depth snapshot into one probe per entry of `declares`, whose value says
/// whether that pass declares reading the snapshot.
struct DepthReader {
    declares: Vec<bool>,
}

fn probe(name: &'static str) -> TargetDeclaration {
    TargetDeclaration::new(name, wgpu::TextureFormat::Rgba32Float, TargetExtent::Frame)
        .with_usage(wgpu::TextureUsages::COPY_SRC)
}

impl GameFeatureFactory for DepthReader {
    fn name(&self) -> &'static str {
        FEATURE
    }

    fn snapshot_reads(&self) -> SnapshotReads {
        DEVICE_DEPTH
    }

    fn targets(&self, _frame: &FrameConfig) -> Vec<TargetDeclaration> {
        PROBES.map(probe).to_vec()
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let mut specs = Vec::new();
        let mut draws = Vec::new();
        for ((index, name), declares) in (0..).zip(PROBES).zip(&self.declares) {
            let spec = GamePassSpec::new(probe_pass(index))
                .at(FrameState::OverSnapshots)
                .writing([ColorOutput::Target(probe(name).layer(0))]);
            specs.push(if *declares {
                spec.reading_snapshots(DEVICE_DEPTH)
            } else {
                spec
            });
            let draw = fullscreen_draw(build, float_binding(), COPY, Vec::new())?;
            draws.push((PassEntry::new(PassSlot::Game(probe_pass(index))), draw));
        }
        let snapshots = build.snapshots.clone();
        Ok(build.fixed_game_pass_source(specs, move |context| {
            let depth = snapshots
                .current()?
                .device_depth
                .expect("a pass declared the device depth");
            let import = Import::texture(
                EngineSemantic::named(SEMANTIC),
                depth.texture.clone(),
                depth.view,
            );
            draws
                .iter_mut()
                .map(|(entry, draw)| {
                    prepare_at(context, draw, *entry, std::slice::from_ref(&import))
                })
                .collect()
        }))
    }
}

fn rig(declares: &[bool]) -> Rig {
    Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(DepthReader {
            declares: declares.to_vec(),
        }));
    })
}

#[test]
fn a_prepared_draw_samples_a_declared_snapshot_without_mapping_it() {
    let _session = SceneTestSession::acquire();
    let mut rig = rig(&[true]);
    for frame in 0..3 {
        rig.render().unwrap();
        let target = rig.renderer.game_targets().texture(PROBES[0]).unwrap();
        let probed = read_texels(&rig, &target, 16);
        let covered = texel(&probed, 4, COVERED.0, COVERED.1)[0];
        assert!(
            (covered - plane_depth()).abs() < 1e-5,
            "frame {frame}: depth {covered}, expected {}",
            plane_depth()
        );
        let cleared = texel(&probed, 4, UNCOVERED.0, UNCOVERED.1)[0];
        assert_eq!(cleared.to_bits(), 1.0_f32.to_bits(), "frame {frame}");
    }
}

#[test]
fn a_snapshot_is_refused_in_a_pass_that_does_not_declare_it() {
    let _session = SceneTestSession::acquire();
    let undeclared = PassEntry::new(PassSlot::Game(probe_pass(1)));
    assert_refusal(
        rig(&[true, false]).render(),
        &format!(
            "pass {undeclared}: external texture binding {SEMANTIC} belongs to this frame or target store and must be mapped"
        ),
    );
}
