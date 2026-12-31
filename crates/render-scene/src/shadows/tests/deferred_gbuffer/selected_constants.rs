//! Frame constants of a selected frame reach the choice they name, and only changed blocks upload.
use super::uniform_groups::{SEMANTIC, group, program};
use super::*;
use crate::draw::{DeclaredChoiceConstants, DeclaredFrame, DeclaredFrameSource, DeclaredFrameView};
use crate::object::game_material::FrameConstantBlock;
use crate::object::{
    GameImportSource, GameMaterialImports, GameMaterialProgram, GameMaterialPrograms, InstanceGroup,
};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};

pub(super) const BLACK: [u8; 4] = [0, 0, 0, 255];
/// Bytes of the scene block and of the frame block.
pub(super) const BLOCK: u32 = 16;

/// Returns the frame it holds and counts how often it is asked.
pub(super) struct ConstantsSource {
    pub(super) frame: Mutex<DeclaredFrame>,
    pub(super) selects: AtomicUsize,
}

impl ConstantsSource {
    pub(super) fn new(frame: DeclaredFrame) -> Arc<Self> {
        Arc::new(Self {
            frame: Mutex::new(frame),
            selects: AtomicUsize::new(0),
        })
    }

    pub(super) fn set(&self, frame: DeclaredFrame) {
        *self.frame.lock() = frame;
    }

    pub(super) fn selects(&self) -> usize {
        self.selects.load(Ordering::Relaxed)
    }
}

impl DeclaredFrameSource for ConstantsSource {
    fn select(
        &self,
        _view: &DeclaredFrameView<'_>,
    ) -> Result<DeclaredFrame, worldrunner_render_post::FrameError> {
        self.selects.fetch_add(1, Ordering::Relaxed);
        Ok(self.frame.lock().clone())
    }
}

fn constant_binding(binding: u32, semantic: &EngineSemantic) -> ResourceBinding {
    ResourceBinding {
        at: BindingAddress { set: 1, binding },
        source: BindingSource::Engine(semantic.clone()),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Uniform {
            min_size: u64::from(BLOCK),
        },
    }
}

/// A uniform-group program that draws the scene block's red, the frame block's green and the
/// group block's blue.
pub(super) fn constants_program(choice: u16) -> GameMaterialProgram {
    let scene = EngineSemantic::named("test.scene_constants");
    let frame = EngineSemantic::named("test.frame_constants");
    let mut imports = GameMaterialImports::default();
    imports.insert(scene.clone(), GameImportSource::FrameConstants(0));
    imports.insert(frame.clone(), GameImportSource::FrameConstants(1));
    let mut value = program(choice).with_imports(1, imports);
    value.frame_constants = [0, 1]
        .map(|index| FrameConstantBlock {
            index,
            bytes: BLOCK,
        })
        .to_vec();
    value.material_layout = ResourceLayout::new(vec![
        ResourceBinding {
            at: BindingAddress { set: 1, binding: 0 },
            source: BindingSource::Engine(EngineSemantic::named(SEMANTIC)),
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Uniform { min_size: 32 },
        },
        constant_binding(1, &scene),
        constant_binding(2, &frame),
    ]);
    value.stages.fragment = StageModule {
        source: StageSource::Wgsl(Arc::from(
            "struct Group { offset: vec2<f32>, colour: vec4<f32>, }; @group(1) @binding(0) var<uniform> selected: Group; @group(1) @binding(1) var<uniform> scene_block: vec4<f32>; @group(1) @binding(2) var<uniform> frame_block: vec4<f32>; @fragment fn fs_constants() -> @location(0) vec4<f32> { return vec4<f32>(scene_block.r, frame_block.g, selected.colour.b, 1.0); }",
        )),
        entry_point: "fs_constants".into(),
        kind: StageKind::Fragment,
    };
    value
}

pub(super) fn constants_programs() -> GameMaterialPrograms {
    let mut programs = GameMaterialPrograms::default();
    programs.register(constants_program(0));
    programs.register(constants_program(1));
    programs
}

pub(super) fn block(value: [f32; 4]) -> Arc<[u8]> {
    value
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}

/// The constants of `choice`, in fresh allocations: `red` in the scene block, `green` in the frame
/// block.
pub(super) fn constants(choice: u16, red: f32, green: f32) -> DeclaredChoiceConstants {
    DeclaredChoiceConstants {
        format: 0,
        choice,
        scene: block([red, 0.0, 0.0, 0.0]),
        frame: block([0.0, green, 0.0, 0.0]),
    }
}

/// A group of `choice` in the left or right half of the picture, with no colour of its own.
pub(super) fn plain_group(id: u64, choice: u16, offset: f32) -> InstanceGroup {
    group(id, choice, offset, [0.0, 0.0, 0.0, 1.0])
}

/// Choice 0 on the left and choice 1 on the right, with `constants`.
pub(super) fn two_choices(constants: Vec<DeclaredChoiceConstants>) -> DeclaredFrame {
    DeclaredFrame {
        groups: vec![plain_group(301, 0, -0.45), plain_group(302, 1, 0.45)],
        constants,
    }
}

pub(super) fn constants_renderer(
    context: &GpuContext,
    programs: &GameMaterialPrograms,
    source: Arc<ConstantsSource>,
) -> ShadowedScene {
    let scene = super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(programs)
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    renderer
}

/// The non-empty colours in the left and in the right half of `pixels`.
pub(super) fn halves(
    pixels: Vec<[u8; 4]>,
    width: usize,
) -> [std::collections::BTreeSet<[u8; 4]>; 2] {
    let mut halves = [const { std::collections::BTreeSet::new() }; 2];
    for (index, pixel) in pixels.into_iter().enumerate() {
        if pixel != [0; 4] {
            halves[usize::from(index % width >= width / 2)].insert(pixel);
        }
    }
    halves
}

/// The halves of the first G-buffer target as the last frame left it.
pub(super) fn drawn_halves(
    renderer: &mut ShadowedScene,
    context: &GpuContext,
) -> [std::collections::BTreeSet<[u8; 4]>; 2] {
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    halves(read_rgba8(context, &texture), texture.width() as usize)
}

pub(super) fn draw_halves(
    renderer: &mut ShadowedScene,
    context: &GpuContext,
) -> [std::collections::BTreeSet<[u8; 4]>; 2] {
    frame(renderer, context);
    drawn_halves(renderer, context)
}

pub(super) fn colours(left: [u8; 4], right: [u8; 4]) -> [std::collections::BTreeSet<[u8; 4]>; 2] {
    [[left].into(), [right].into()]
}
