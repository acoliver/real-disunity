//! The game, readback and expected values of the level reducer tests.
use crate::fixture::{Rig, SIZE, quad_scene};
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PlanningViews,
    PrepareContext, PreparedAccess, PreparedFeature,
};
use worldrunner_render_program::binding::{BindingSource, EngineSemantic};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{ImportedDispatch, ProgramRuntime};
use worldrunner_render_scene::{
    compositor::{
        GameBuild, GameFeatureFactory, GameLevel, GamePasses, GameTargets, LevelReducer,
        LevelReducerError, ReduceKernel, ReduceRequest, TargetDeclaration, TargetExtent,
    },
    wgpu,
};

pub(super) const TARGET: &str = "reducer.test";
pub(super) const ALT_TARGET: &str = "reducer.error";
const FILL_WGSL: &str = r"
@group(0) @binding(0) var image: texture_storage_2d<rgba8unorm, write>;
@compute @workgroup_size(8, 8, 1)
fn fill(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(image);
    if all(id.xy < size) {
        let x = id.x;
        let y = id.y;
        let r = (x * 17u + y * 3u + 7u) % 251u;
        let g = (x * 5u + y * 19u + 31u) % 251u;
        let b = (x * 11u + y * 7u + 83u) % 251u;
        let a = (x * 13u + y * 23u + 149u) % 251u;
        textureStore(image, vec2<i32>(id.xy), vec4<f32>(f32(r), f32(g), f32(b), f32(a)) / 255.0);
    }
}";

#[derive(Clone, Copy)]
pub(super) enum Step {
    Fill(GameLevel),
    Reduce(ReduceRequest),
}
pub(super) struct Script {
    size: [u32; 2],
    mips: u32,
    layers: u32,
    format: wgpu::TextureFormat,
    pub(super) reads: Vec<GameLevel>,
    pub(super) planned: Vec<GameLevel>,
    pub(super) steps: Vec<Step>,
    pub(super) results:
        Vec<Result<worldrunner_render_scene::compositor::ReducedLevel, LevelReducerError>>,
}
pub(super) type Shared = Arc<Mutex<Script>>;

fn declaration(script: &Script) -> TargetDeclaration {
    TargetDeclaration::new(TARGET, script.format, TargetExtent::Fixed(script.size))
        .layers(script.layers)
        .mips(script.mips)
        .persistent()
        .with_usage(
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        )
}

struct ReducerGame(Shared);
impl GameFeatureFactory for ReducerGame {
    fn name(&self) -> &'static str {
        "level reducer test"
    }
    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![
            declaration(&self.0.lock().unwrap()),
            TargetDeclaration::new(
                ALT_TARGET,
                wgpu::TextureFormat::Rgba8UnormSrgb,
                TargetExtent::Fixed([16, 8]),
            )
            .mips(2)
            .persistent()
            .with_usage(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC),
        ]
    }
    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let runtime = ProgramRuntime::new(
            context.context.device().clone(),
            context.context.submission().clone(),
            AllocationBudget(1 << 24),
        );
        let module = StageProgram::new(
            StageModule {
                source: StageSource::Wgsl(FILL_WGSL.into()),
                entry_point: "fill".into(),
                kind: StageKind::Compute,
            },
            StageDeclarations::default(),
        )
        .map_err(|error| FrameError::FeaturePreparation {
            feature: "level reducer test",
            reason: error.to_string(),
        })?;
        let stage = module
            .with_reflected_resources(|name, kind| match name {
                "image" => Ok((
                    BindingSource::Engine(EngineSemantic::named("level.destination")),
                    kind,
                )),
                _ => Err(format!("unexpected resource {name}")),
            })
            .map_err(|error| FrameError::FeaturePreparation {
                feature: "level reducer test",
                reason: error.to_string(),
            })?;
        let fill =
            runtime
                .compute_program(&stage)
                .map_err(|error| FrameError::FeaturePreparation {
                    feature: "level reducer test",
                    reason: error.to_string(),
                })?;
        let reducer =
            LevelReducer::build(&runtime).map_err(|error| FrameError::FeaturePreparation {
                feature: "level reducer test",
                reason: error.to_string(),
            })?;
        let parts = Arc::new(Mutex::new(Parts {
            runtime,
            fill,
            reducer,
        }));
        Ok(Box::new(ReducerFeature {
            targets: context.targets.clone(),
            parts,
            script: self.0.clone(),
        }))
    }
}
struct Parts {
    runtime: ProgramRuntime,
    fill: worldrunner_render_program::runtime::ComputeProgram,
    reducer: LevelReducer,
}
struct ReducerFeature {
    targets: GameTargets,
    parts: Arc<Mutex<Parts>>,
    script: Shared,
}
impl FrameFeature for ReducerFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }
    fn plan(
        &self,
        _passes: &mut Vec<worldrunner_render_post::PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let script = self.script.lock().unwrap();
        let target = declaration(&script);
        let resources = |levels: &[GameLevel]| {
            levels
                .iter()
                .map(|level| target.mip(level.layer, level.mip))
                .collect::<Vec<_>>()
        };
        self.targets.plan_prepared(
            &resources(&script.reads),
            &resources(&script.planned),
            views,
        )?;
        Ok(self.declare())
    }
    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(ReducerFrame {
            targets: self.targets.clone(),
            parts: self.parts.clone(),
            script: self.script.clone(),
        }))
    }
}
struct ReducerFrame {
    targets: GameTargets,
    parts: Arc<Mutex<Parts>>,
    script: Shared,
}
impl ReducerFrame {
    fn prepare_fill(
        &self,
        context: &mut PrepareContext<'_>,
        parts: &mut Parts,
        level: GameLevel,
    ) -> Result<(), FrameError> {
        let import = self.targets.import_level(
            TARGET,
            EngineSemantic::named("level.destination"),
            level,
            worldrunner_render_scene::compositor::LevelAccess::Storage,
        )?;
        let texture = self.targets.texture(TARGET)?;
        let width = (texture.width() >> level.mip).max(1);
        let height = (texture.height() >> level.mip).max(1);
        let dispatch = parts
            .runtime
            .prepare_imported_dispatch(&ImportedDispatch {
                program: &parts.fill,
                bindings: &[],
                imports: &[import],
                groups: [width.div_ceil(8), height.div_ceil(8), 1],
                owners: &[],
            })
            .map_err(|error| FrameError::FeaturePreparation {
                feature: "level reducer test",
                reason: error.to_string(),
            })?;
        let write = worldrunner_render_post::ResourceRef {
            name: TARGET,
            version: 0,
            mip: level.mip,
            layer: level.layer,
        };
        context.record_prepared(
            "level fill",
            PreparedAccess {
                reads: &[],
                writes: &[write],
            },
            Box::new(dispatch),
        )
    }

    fn prepare_reduce(
        &self,
        context: &mut PrepareContext<'_>,
        parts: &mut Parts,
        request: ReduceRequest,
    ) -> Result<(), FrameError> {
        let result = parts
            .reducer
            .reduce(&mut parts.runtime, context, &self.targets, request);
        let failure = result.as_ref().err().map(ToString::to_string);
        self.script.lock().unwrap().results.push(result);
        if let Some(reason) = failure {
            return Err(FrameError::FeaturePreparation {
                feature: "level reducer test",
                reason,
            });
        }
        Ok(())
    }
}

impl PreparedFeature for ReducerFrame {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let steps = self.script.lock().unwrap().steps.clone();
        let mut guard = self.parts.lock().unwrap();
        let parts = &mut *guard;
        for step in steps {
            match step {
                Step::Fill(level) => self.prepare_fill(context, parts, level)?,
                Step::Reduce(request) => self.prepare_reduce(context, parts, request)?,
            }
        }
        Ok(())
    }

    fn draw(
        &self,
        _context: &DrawContext,
        _pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}

pub(super) fn script(
    size: [u32; 2],
    mips: u32,
    layers: u32,
    planned: &[GameLevel],
    steps: &[Step],
) -> Shared {
    Arc::new(Mutex::new(Script {
        size,
        mips,
        layers,
        format: wgpu::TextureFormat::Rgba8Unorm,
        reads: Vec::new(),
        planned: planned.to_vec(),
        steps: steps.to_vec(),
        results: Vec::new(),
    }))
}
pub(super) fn request(
    source: GameLevel,
    destination: GameLevel,
    kernel: ReduceKernel,
) -> ReduceRequest {
    ReduceRequest {
        source_target: TARGET,
        source,
        destination_target: TARGET,
        destination,
        kernel,
    }
}
pub(super) fn run(shared: &Shared) -> Result<Rig, FrameError> {
    let inventory = GamePasses::new().with(Arc::new(ReducerGame(shared.clone())));
    let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = inventory;
    });
    let submitted = rig.context.submission().submitted_serial();
    let frame = rig.render();
    if frame.is_err() {
        assert_eq!(rig.context.submission().submitted_serial(), submitted);
    }
    frame?;
    Ok(rig)
}
pub(super) fn source_level(mip: u32) -> GameLevel {
    GameLevel { layer: 0, mip }
}
pub(super) fn destination_level(mip: u32) -> GameLevel {
    GameLevel { layer: 1, mip }
}
pub(super) fn fill_level(mip: u32) -> Step {
    Step::Fill(source_level(mip))
}

pub(super) fn read_level(rig: &Rig, texture: &wgpu::Texture, level: GameLevel) -> Vec<[u8; 4]> {
    let width = (texture.width() >> level.mip).max(1);
    let height = (texture.height() >> level.mip).max(1);
    let row = width * 4;
    let pitch =
        row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = rig.context.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("reducer readback"),
        size: u64::from(pitch * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let mut encoder = rig
        .context
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: level.mip,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: level.layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    rig.context
        .submission()
        .submit_commands([encoder.finish()])
        .unwrap()
        .index()
        .unwrap();
    let bytes = rig.read_buffer(&buffer);
    let bytes = &bytes;
    (0..height as usize)
        .flat_map(|y| {
            (0..width as usize).map(move |x| {
                let at = y * pitch as usize + x * 4;
                bytes[at..at + 4].try_into().unwrap()
            })
        })
        .collect()
}
pub(super) fn texel(x: u32, y: u32) -> [u8; 4] {
    [
        ((x * 17 + y * 3 + 7) % 251) as u8,
        ((x * 5 + y * 19 + 31) % 251) as u8,
        ((x * 11 + y * 7 + 83) % 251) as u8,
        ((x * 13 + y * 23 + 149) % 251) as u8,
    ]
}
pub(super) fn assert_copy(rig: &Rig, mip: u32, kernel: ReduceKernel) {
    let texture = rig.renderer.game_targets().texture(TARGET).unwrap();
    let width = (texture.width() >> mip).max(1);
    let height = (texture.height() >> mip).max(1);
    let actual = read_level(rig, &texture, destination_level(mip));
    for y in 0..height {
        for x in 0..width {
            let expected = texel(x, y);
            let actual = actual[(y * width + x) as usize];
            if kernel == ReduceKernel::CopyLinear {
                assert_eq!(actual, expected, "texel ({x},{y})");
            } else {
                assert!(
                    actual
                        .iter()
                        .zip(srgb_texel(expected))
                        .all(|(a, e)| a.abs_diff(e) <= 1),
                    "texel ({x},{y}): {actual:?}"
                );
            }
        }
    }
}
pub(super) fn srgb_decode(byte: u8) -> f64 {
    let v = f64::from(byte) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
pub(super) fn srgb_encode(value: f64) -> u8 {
    let v = if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    let scaled = (v.clamp(0.0, 1.0) * 255.0).round();
    (0..=u8::MAX)
        .find(|byte| f64::from(*byte) >= scaled)
        .unwrap()
}
pub(super) fn srgb_texel(value: [u8; 4]) -> [u8; 4] {
    [
        srgb_encode(f64::from(value[0]) / 255.0),
        srgb_encode(f64::from(value[1]) / 255.0),
        srgb_encode(f64::from(value[2]) / 255.0),
        value[3],
    ]
}

/// The texels a fill leaves in a level of `width` by `height`.
pub(super) fn filled(width: u32, height: u32) -> Vec<[u8; 4]> {
    (0..height)
        .flat_map(|y| (0..width).map(move |x| texel(x, y)))
        .collect()
}

/// Checks every destination texel against its four stored source texels, within one byte step.
/// A source of one row or column repeats it.
pub(super) fn assert_linear_average(
    source: &[[u8; 4]],
    output: &[[u8; 4]],
    width: u32,
    height: u32,
) {
    let out_width = (width / 2).max(1);
    let out_height = (height / 2).max(1);
    assert_eq!(source.len(), (width * height) as usize);
    assert_eq!(output.len(), (out_width * out_height) as usize);
    for y in 0..out_height {
        for x in 0..out_width {
            let at = |dx: u32, dy: u32| {
                let column = (x * 2 + dx).min(width - 1);
                let row = (y * 2 + dy).min(height - 1);
                source[(row * width + column) as usize]
            };
            let inputs = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
            let expected: [u8; 4] = std::array::from_fn(|channel| {
                let sum: u16 = inputs.iter().map(|value| u16::from(value[channel])).sum();
                u8::try_from((sum + 2) / 4).unwrap()
            });
            assert!(
                output[(y * out_width + x) as usize]
                    .iter()
                    .zip(expected)
                    .all(|(actual, expected)| actual.abs_diff(expected) <= 1),
                "texel ({x},{y})"
            );
        }
    }
}
