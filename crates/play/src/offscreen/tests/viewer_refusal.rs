//! Partial renderer-list planning must not leak a packet or poison the next viewer update.

use std::ops::Range;
use std::path::Path;

use glam::{Quat, Vec3};
use worldrunner_disunity_runtime::{MeshChannels, PlayerTexture, TextureSampler};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::contracts::{
    AccessMode, AllocationKey, BufferUseKind, RasterId, TypedOperation, TypedWork,
};
use worldrunner_render_post::{AttachmentLoad, AuthoredEntry, StageId};
use worldrunner_render_program::offscreen::PendingOffscreen;
use worldrunner_render_program::runtime::RuntimeStats;
use worldrunner_render_program::unity::offscreen::OffscreenError;
use worldrunner_render_program::unity::shader::ProgramShader;
use worldrunner_render_program::unity::synthetic::shaders::{POSITION, no_cull, variant};
use worldrunner_render_program::unity::synthetic::{
    FRAGMENT, PassSpec, VERTEX, binding, constant_buffer, matrix_member, shader, slot,
};
use worldrunner_unity_serialized::shader_parameters::{
    BufferMember, ResourceKind, VariantParameters,
};
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialId, OffscreenWork, PropertyValue, RenderTextureId, RendererListDesc,
    ShaderSource, TargetRef,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{ComponentHandle, MeshRenderer, World};

use super::gpu::{MESH, Quad};
use super::{lists, support};
use crate::PlayError;
use crate::gpu_player::{PlayerGpu, TestFrameHost};
use crate::offscreen::defaults::ShaderFill;
use crate::offscreen::{
    AssetError, Assets, LoadedShader, OBJECT_TO_WORLD, OffscreenAdapter, Settings, ShaderLoadError,
    ShaderSupply,
};

const SHADER: &str = "viewer-refusal-pair";
const VALUE: &str = "_NextTakeValue";
pub(crate) const BLOCK: u64 = 80;
pub(crate) const BASELINE: [f32; 2] = [0.125, 0.25];
pub(crate) const REFUSED_SECOND: f32 = 0.375;
pub(crate) const NEXT: [f32; 2] = [BASELINE[0], 0.5];
const WGSL: &str = "
struct Draw { object_to_world: mat4x4<f32>, value: f32 }
@group(0) @binding(0) var<uniform> draw: Draw;
@vertex fn vs_main(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return draw.object_to_world * vec4<f32>(position, 1.0);
}
@fragment fn fs_main() -> @location(0) vec4<f32> {
    return vec4<f32>(draw.value, 0.0, 0.0, 1.0);
}";

#[test]
fn viewer_second_list_refusal_keeps_next_pair_equal_to_cold() {
    let warm = noop_player();
    let second_offset = second_offset(&warm);
    let (mut fixture, baseline) = seed_pair(&warm, second_offset);
    let after = refuse_second_list(&warm, &mut fixture, second_offset);

    warm.test_offscreen()
        .set_constants_total_limit(second_offset + BLOCK);
    fixture.set_second(NEXT[1]);
    let recovered = inspect(&warm, offer(&warm, &mut fixture));
    let cold = noop_player();
    cold.test_offscreen()
        .set_constants_total_limit(second_offset + BLOCK);
    let expected = inspect(&cold, offer(&cold, &mut Pair::new(NEXT)));
    assert_eq!(
        recovered.commands, expected.commands,
        "next retained packet matches a cold build"
    );
    assert_pair(&recovered.commands, NEXT, second_offset);

    // Planning took the prior import keys, but refusal never reached finish to return them.
    // Even the unchanged first list must rebuild against the newly imported target key.
    assert_ne!(recovered.color, baseline.color);
    let recovery = stats(&warm);
    assert_lists(after, recovery, (2, 0));

    let unchanged = inspect(&warm, offer(&warm, &mut fixture));
    assert_eq!(
        unchanged, recovered,
        "the immediately following replay keeps the recovered packet"
    );
    assert_lists(recovery, stats(&warm), (0, 2));
    assert_eq!(
        warm.report().errors.len(),
        1,
        "no new build or export errors"
    );
    assert_eq!(warm.report().refused_works, 1);
    assert_eq!(warm.report().work.last().unwrap().phases.refusals, 0);
    assert!(cold.report().errors.is_empty());
    assert_lists(RuntimeStats::default(), stats(&cold), (2, 0));

    // With the same effective limit and material edit, and no refused offer, list one replays and
    // list two packs its edited constants again.
    let control = noop_player();
    let (mut fixture, baseline) = seed_pair(&control, second_offset);
    let before = stats(&control);
    fixture.set_second(NEXT[1]);
    let edited = inspect(&control, offer(&control, &mut fixture));
    assert_eq!(edited.commands, expected.commands);
    assert_eq!(edited.color, baseline.color);
    assert_lists(before, stats(&control), (0, 2));
    assert!(control.report().errors.is_empty());
}

fn cancel_keyword(fixture: &mut Pair) {
    for enabled in [true, false] {
        fixture
            .world
            .record_offscreen(OffscreenWork::SetGlobalKeyword {
                name: "VIEWER_REPLAY_UNUSED".into(),
                enabled,
            })
            .unwrap();
    }
}

#[test]
fn viewer_replays_pair_after_redundant_global_keyword_writes() {
    let warm = noop_player();
    let (mut fixture, baseline) = seed_pair(&warm, second_offset(&warm));
    let before = stats(&warm);

    cancel_keyword(&mut fixture);
    let shifted = offer(&warm, &mut fixture);
    let after = stats(&warm);
    assert_lists(before, after, (0, 2));
    assert_eq!(inspect(&warm, shifted), baseline);

    let unchanged = offer(&warm, &mut fixture);
    assert_lists(after, stats(&warm), (0, 2));
    assert_eq!(inspect(&warm, unchanged), baseline);
}

#[test]
fn viewer_replays_unchanged_first_list_after_cancelled_keyword_and_second_edit() {
    let warm = noop_player();
    let offset = second_offset(&warm);
    let (mut fixture, baseline) = seed_pair(&warm, offset);
    let before = stats(&warm);

    cancel_keyword(&mut fixture);
    fixture.set_second(NEXT[1]);
    let recovered = inspect(&warm, offer(&warm, &mut fixture));
    let after = stats(&warm);
    // List two's repack shares the bytes of the pushes it did not change, so it fits the same
    // limit and replays; its commands match a cold build below.
    assert_lists(before, after, (0, 2));
    assert_eq!(
        recovered.color, baseline.color,
        "the target allocation is preserved"
    );
    assert_pair(&recovered.commands, NEXT, offset);

    let cold = noop_player();
    cold.test_offscreen()
        .set_constants_total_limit(offset + BLOCK);
    let expected = inspect(&cold, offer(&cold, &mut Pair::new(NEXT)));
    assert_eq!(recovered.commands, expected.commands);
    assert_pair(&expected.commands, NEXT, offset);
    assert_lists(RuntimeStats::default(), stats(&cold), (2, 0));

    let unchanged = inspect(&warm, offer(&warm, &mut fixture));
    assert_eq!(unchanged, recovered);
    assert_lists(after, stats(&warm), (0, 2));
    assert!(warm.report().errors.is_empty());
    assert!(cold.report().errors.is_empty());
}

fn refuse_second_list(player: &PlayerGpu, fixture: &mut Pair, second_offset: u64) -> RuntimeStats {
    let before = stats(player);
    // The exact `needed` includes alignment after list one's block. List two fits on
    // its own, so list one had already placed its block. With neither a pack nor a
    // pack-cache hit for that block, its placement came from whole-list replay.
    player.test_offscreen().set_constants_total_limit(BLOCK);
    fixture.set_second(REFUSED_SECOND);
    fixture.record();
    assert!(
        player.frame_for_viewer(fixture, None).unwrap().is_none(),
        "the viewer must receive no packet from the refused pair"
    );
    let error = OffscreenError::ConstantsOverBudget {
        needed: second_offset + BLOCK,
        budget: BLOCK,
    }
    .to_string();
    assert_final_refusal(player, &error);
    let after = stats(player);
    // Only list two's material value changed, so it first repacks its block in place. That
    // repack runs over the budget and is a miss, and planning list two again packs the block
    // a second time before the build is refused with the same error.
    assert_eq!(
        after.blocks_packed - before.blocks_packed,
        2,
        "list two packed by its repack and again by its build"
    );
    assert_eq!(
        after.blocks_reused, before.blocks_reused,
        "list one did not use the pack cache"
    );
    assert_eq!(
        after.lists_replayed, before.lists_replayed,
        "no refused replay is published"
    );
    assert_eq!(
        after.lists_built, before.lists_built,
        "no refused build is published"
    );
    after
}

fn seed_pair(player: &PlayerGpu, second_offset: u64) -> (Pair, Packet) {
    player
        .test_offscreen()
        .set_constants_total_limit(second_offset + BLOCK);
    let mut fixture = Pair::new(BASELINE);
    let baseline = inspect(player, offer(player, &mut fixture));
    assert_pair(&baseline.commands, BASELINE, second_offset);
    let seeded = stats(player);
    assert_lists(RuntimeStats::default(), seeded, (2, 0));
    assert_eq!((seeded.blocks_packed, seeded.blocks_reused), (2, 0));

    // Establish that this viewer caller and fixture can replay both lists before refusal.
    assert_eq!(inspect(player, offer(player, &mut fixture)), baseline);
    let before = stats(player);
    assert_lists(seeded, before, (0, 2));
    assert_eq!(before.blocks_packed, seeded.blocks_packed);
    assert_eq!(before.blocks_reused, seeded.blocks_reused);
    (fixture, baseline)
}

fn stats(player: &PlayerGpu) -> RuntimeStats {
    player.test_offscreen().runtime_mut().stats()
}

fn assert_lists(before: RuntimeStats, after: RuntimeStats, expected: (u64, u64)) {
    assert_eq!(
        (
            after.lists_built - before.lists_built,
            after.lists_replayed - before.lists_replayed,
        ),
        expected,
        "(lists built, lists replayed)"
    );
}

fn assert_final_refusal(player: &PlayerGpu, error: &str) {
    assert_eq!(
        player.take_refusal().as_deref(),
        Some(format!("frame refused by the GPU: {error}").as_str())
    );
    let report = player.report();
    assert_eq!(report.errors.get(error), Some(&1), "{:?}", report.errors);
    assert_eq!(report.refused_works, 1);
    let refused = report.work.last().unwrap();
    assert_eq!(refused.error.as_deref(), Some(error));
    assert_eq!(refused.built, 2, "both lists reached the build");
    assert_eq!((refused.phases.refusals, refused.phases.probes), (1, 0));
    assert_eq!(player.test_offscreen().authority().submitted_serial(), 0);
}

pub(crate) fn second_offset(player: &PlayerGpu) -> u64 {
    BLOCK.next_multiple_of(u64::from(
        player
            .test_offscreen()
            .runtime_mut()
            .device()
            .limits()
            .min_uniform_buffer_offset_alignment,
    ))
}

pub(crate) fn noop_player() -> PlayerGpu {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let player = PlayerGpu::on(
        device,
        SubmissionAuthority::new(queue),
        AllocationBudget(64 << 20),
        Path::new(env!("CARGO_MANIFEST_DIR")),
    )
    .unwrap();
    player
        .test_offscreen()
        .set_test_adapter(OffscreenAdapter::with_supply(
            PairShader,
            Settings::cameras(),
        ));
    // A screen is wanted from the start, as a window asks it; the retained
    // driver re-asks at each resize but never brings a taken-away screen back.
    player.set_screen(Some([64, 64]));
    player
}

pub(crate) fn offer(player: &PlayerGpu, fixture: &mut Pair) -> PendingOffscreen {
    fixture.record();
    player
        .frame_for_viewer(fixture, None)
        .unwrap()
        .expect("valid pair reaches the viewer")
}

pub(crate) struct Pair {
    world: World,
    target: RenderTextureId,
    camera: ComponentHandle,
    materials: [MaterialId; 2],
}

impl Pair {
    pub(crate) fn new(values: [f32; 2]) -> Self {
        let mut world = support::world();
        let shader = support::shader(&mut world, SHADER);
        let materials = std::array::from_fn(|_| support::material(&mut world, shader));
        for (material, value) in materials.into_iter().zip(values) {
            support::set(
                &mut world,
                material,
                PropertyValue::Float(VALUE.into(), value),
            );
        }
        support::renderer(&mut world, 0, MESH, vec![Some(materials[0])]);
        // Hold the override material in the cull's renderer set. Its own renderer is
        // outside the lists' queue range, so each list still draws the same single quad.
        support::renderer_with(
            &mut world,
            (0, true),
            MESH,
            MeshRenderer {
                material_count: 1,
                slot_materials: vec![Some(materials[1])],
                render_queue: Some(4000),
                ..MeshRenderer::default()
            },
        );
        let target = support::render_texture(&mut world, [8, 8]);
        let camera = support::camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
        Self {
            world,
            target,
            camera,
            materials,
        }
    }

    pub(crate) fn set_second(&mut self, value: f32) {
        support::set(
            &mut self.world,
            self.materials[1],
            PropertyValue::Float(VALUE.into(), value),
        );
    }

    pub(crate) fn record(&mut self) {
        let world = &mut self.world;
        world
            .record_offscreen(OffscreenWork::SetRenderTarget {
                color: vec![TargetRef::Render(self.target)],
                depth: None,
                mip: 0,
                face: -1,
                slice: -1,
            })
            .unwrap();
        world
            .record_offscreen(OffscreenWork::Cull {
                id: 5,
                camera: self.camera,
                culling_mask: u32::MAX,
                planes: Vec::new(),
                options: 0,
            })
            .unwrap();
        for material in self.materials {
            let mut desc = lists::drawing(&["SRPDefaultUnlit"]);
            let RendererListDesc::Draw {
                override_material, ..
            } = &mut desc
            else {
                unreachable!("drawing creates a draw list");
            };
            *override_material = Some(material);
            lists::draw(world, desc);
        }
    }
}

impl TestFrameHost for Pair {
    fn graphics_snapshot(&mut self) -> Result<GraphicsSnapshot, PlayError> {
        Ok(support::snapshot(&mut self.world))
    }

    /// The pair records no dispatch.
    fn flush_pending_dispatches(&mut self) -> Result<(), PlayError> {
        Ok(())
    }
}

impl Assets for Pair {
    fn mesh(&self, identity: u64, known: u64) -> Result<Option<MeshChannels>, AssetError> {
        Quad.mesh(identity, known)
    }

    fn texture(&self, identity: u64, known: u64) -> Result<Option<PlayerTexture>, AssetError> {
        Quad.texture(identity, known)
    }

    fn sampler(&self, identity: u64) -> Result<Option<TextureSampler>, AssetError> {
        Quad.sampler(identity)
    }
}

struct PairShader;

impl ShaderSupply for PairShader {
    fn load(&mut self, source: &ShaderSource) -> Result<LoadedShader, ShaderLoadError> {
        assert_eq!(source.file, format!("{SHADER}.assets"));
        let scalar = BufferMember {
            name: VALUE.into(),
            kind: 0,
            rows: 1,
            columns: 1,
            is_matrix: false,
            array_size: 0,
            offset: 64,
        };
        let parameters = VariantParameters {
            constant_buffers: vec![constant_buffer(
                "Draw",
                i32::try_from(BLOCK).unwrap(),
                vec![matrix_member(OBJECT_TO_WORLD, 0), scalar],
            )],
            bindings: vec![binding(
                "Draw",
                slot(0, 0, VERTEX | FRAGMENT),
                ResourceKind::ConstantBuffer,
            )],
        };
        let mut variant = variant(&[], WGSL, "fs_main", parameters);
        variant.channels = vec![[POSITION, 0]];
        let synthetic = no_cull(shader(
            &[],
            &[PassSpec {
                tags: vec![],
                variants: vec![variant],
            }],
        ));
        let program = ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap();
        Ok(LoadedShader {
            passes: program.pass_count(),
            program,
            queue: 2000,
            texture_defaults: Vec::new(),
            declared_defaults: Vec::new(),
            fill: ShaderFill::default(),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Packet {
    color: AllocationKey,
    pub(crate) commands: Vec<Command>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Command {
    id: RasterId,
    work: Payload,
}

#[derive(Debug, PartialEq, Eq)]
enum Payload {
    Upload {
        range: Range<u64>,
        version: u32,
        bytes: Vec<u8>,
    },
    Draw {
        geometry: (bool, Range<u32>, Range<u32>),
        reads: Vec<(BufferUseKind, Range<u64>, u32)>,
        color_versions: (Option<u32>, u32),
        store: wgpu::StoreOp,
    },
}

fn inspect(player: &PlayerGpu, packet: PendingOffscreen) -> Packet {
    let mut offscreen = player.test_offscreen();
    let device = offscreen.runtime_mut().device().clone();
    let authority = offscreen.authority();
    // CPU contract admission only. Drop the noop encoder without recording or submitting.
    let frame = authority.begin(&device).unwrap();
    let admitted = packet
        .admit(&frame)
        .expect("viewer packet passes CPU contracts");
    let mut target = None;
    let commands = admitted
        .entries()
        .map(|entry| {
            let AuthoredEntry::Program { operation, .. } = entry else {
                panic!("expected only authored program entries");
            };
            command(operation, &mut target)
        })
        .collect();
    drop(admitted);
    drop(frame);
    assert_eq!(authority.submitted_serial(), 0);
    Packet {
        color: target.expect("both lists write the same color attachment"),
        commands,
    }
}

pub(crate) fn inspect_pending(packet: &PendingOffscreen) -> Packet {
    let mut target = None;
    let commands = packet
        .operations_for_test()
        .iter()
        .map(|operation| command(operation, &mut target))
        .collect();
    Packet {
        color: target.expect("both lists write the same color attachment"),
        commands,
    }
}

fn command(operation: &TypedOperation, target: &mut Option<AllocationKey>) -> Command {
    let work = match &operation.work {
        TypedWork::Upload { destination, bytes } => Payload::Upload {
            range: destination.range(),
            version: destination.version(),
            bytes: bytes.clone(),
        },
        TypedWork::Draws { draws, pass } => {
            let [draw] = draws.as_slice() else {
                panic!("expected one quad draw per list");
            };
            let [Some(color)] = pass.colors.as_slice() else {
                panic!("expected one color attachment");
            };
            assert_eq!(pass.id, operation.id);
            let key = color.view.allocation();
            assert_eq!(*target.get_or_insert(key), key);
            assert!(pass.depth.is_none());
            assert!(color.resolve.is_none());
            assert!(matches!(color.load, AttachmentLoad::Load));
            let reads = operation
                .buffers
                .iter()
                .map(|read| {
                    assert_eq!(read.access, AccessMode::Read);
                    (read.kind, read.view.range(), read.view.version())
                })
                .collect();
            Payload::Draw {
                geometry: draw.geometry_ranges(),
                reads,
                color_versions: (color.before, color.view.version()),
                store: color.store,
            }
        }
        _ => panic!("unexpected authored operation {:?}", operation.id),
    };
    Command {
        id: operation.id,
        work,
    }
}

pub(crate) fn assert_pair(commands: &[Command], values: [f32; 2], second_offset: u64) {
    let [upload, first, second] = commands else {
        panic!("expected one upload then two lists: {commands:?}");
    };
    assert_eq!(
        upload.id,
        RasterId::new(StageId::new("offscreen constants", 0), 0)
    );
    let [first_bytes, second_bytes] = values.map(|value| {
        glam::Mat4::IDENTITY
            .to_cols_array()
            .into_iter()
            .chain([value, 0., 0., 0.])
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    });
    let mut bytes = first_bytes;
    bytes.resize(usize::try_from(second_offset).unwrap(), 0);
    bytes.extend(second_bytes);
    assert_eq!(
        upload.work,
        Payload::Upload {
            range: 0..second_offset + BLOCK,
            version: 1,
            bytes
        }
    );
    for (index, (command, offset)) in (0_u32..).zip([(first, 0), (second, second_offset)]) {
        assert_eq!(
            command.id,
            RasterId::new(StageId::new("offscreen list", 0), index)
        );
        assert_eq!(
            command.work,
            Payload::Draw {
                geometry: (true, 0..6, 0..1),
                reads: vec![
                    (BufferUseKind::Uniform, offset..offset + BLOCK, 1),
                    (BufferUseKind::Vertex, 0..48, 0),
                    (BufferUseKind::Index, 80..104, 0)
                ],
                color_versions: (Some(index), index + 1),
                store: wgpu::StoreOp::Store,
            }
        );
    }
}
