//! GPU acceptance tests for game-authored page encoders.
use crate::fixture::{Rig, SIZE, quad_scene};
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::{configuration::AllocationBudget, submission::Publications};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PlanningViews,
    PrepareContext, PreparedAccess, PreparedFeature,
};
use worldrunner_render_program::binding::{BindingSource, EngineSemantic};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{ImportedDispatch, ProgramRuntime};
use worldrunner_render_scene::compositor::{
    GameBuild, GameFeatureFactory, GameLevel, GamePasses, GameTargets, LevelAccess, PageArrays,
    PageArraysDescription, PageEncoder, PageEncoderError, PageEncoderMip, PageEncoderOutput,
    PageEncoderSpec, PageRequest, PageWork, TargetDeclaration, TargetExtent,
};
use worldrunner_render_scene::wgpu;

const SOURCE: &str = "encoder.source";
const BC4: &str = "encoder.bc4";
const BC5: &str = "encoder.bc5";
const MIPS: u32 = 2;
const EXTENT: [u32; 2] = [8, 8];
const ENCODE: &str = r"
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var out4: texture_storage_2d<rg32uint, write>;
@group(0) @binding(2) var out5: texture_storage_2d<rgba32uint, write>;
@compute @workgroup_size(1, 1, 1)
fn encode(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = vec2<i32>(id.xy * 4u);
    let v = u32(textureLoad(src, p, 0).r * 255.0 + 0.5);
    let g = u32(textureLoad(src, p, 0).g * 255.0 + 0.5);
    textureStore(out4, vec2<i32>(id.xy), vec4<u32>(v | (v << 8u), 0u, 0u, 0u));
    textureStore(out5, vec2<i32>(id.xy), vec4<u32>(v | (v << 8u), 0u, g | (g << 8u), 0u));
}";
const FILL: &str = r"
@group(0) @binding(0) var out: texture_storage_2d<rgba8unorm, write>;
@compute @workgroup_size(1, 1, 1)
fn fill(@builtin(global_invocation_id) id: vec3<u32>) {
    let d = textureDimensions(out);
    if all(id.xy < d) {
        textureStore(out, vec2<i32>(id.xy), vec4<f32>(f32(VALUE) / 255.0, f32(VALUE + 17u) / 255.0, 0.0, 1.0));
    }
}";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    BadLayer,
    Unstaged,
}
#[derive(Clone, Copy)]
struct Options {
    fill: bool,
    key: u32,
    second_key: Option<u32>,
    fault: Fault,
}
struct Shared {
    arrays: PageArrays<u32>,
    options: Options,
    pages: Vec<(u32, u32)>,
    active: bool,
}
struct Factory(Arc<Mutex<Shared>>);
struct Feature {
    targets: GameTargets,
    shared: Arc<Mutex<Shared>>,
    encoder: Arc<PageEncoder>,
    runtime: Arc<Mutex<ProgramRuntime>>,
}

fn declaration(name: &'static str, format: wgpu::TextureFormat) -> TargetDeclaration {
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC;
    let usage = if format.is_compressed() {
        usage
    } else {
        usage | wgpu::TextureUsages::STORAGE_BINDING
    };
    TargetDeclaration::new(name, format, TargetExtent::Fixed(EXTENT))
        .layers(2)
        .mips(MIPS)
        .persistent()
        .with_usage(usage)
}
fn stage() -> StageProgram {
    StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(ENCODE.into()),
            entry_point: "encode".into(),
            kind: StageKind::Compute,
        },
        StageDeclarations::default(),
    )
    .unwrap()
    .with_reflected_resources(|name, kind| {
        let semantic = match name {
            "src" => "encoder.input",
            "out4" => "encoder.output4",
            "out5" => "encoder.output5",
            _ => return Err(format!("unexpected binding {name}")),
        };
        Ok((BindingSource::Engine(EngineSemantic::named(semantic)), kind))
    })
    .unwrap()
}
fn spec() -> PageEncoderSpec {
    PageEncoderSpec {
        stage: stage(),
        source_semantic: "encoder.input",
        workgroup_size: [1, 1],
        mips: (0..MIPS)
            .map(|_| PageEncoderMip {
                source_target: SOURCE,
                constants: Vec::new(),
            })
            .collect(),
        outputs: vec![
            PageEncoderOutput {
                binding: "encoder.output4",
                target: BC4,
            },
            PageEncoderOutput {
                binding: "encoder.output5",
                target: BC5,
            },
        ],
    }
}
impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        "page encoder test"
    }
    fn targets(&self, _: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![
            declaration(SOURCE, wgpu::TextureFormat::Rgba8Unorm),
            declaration(BC4, wgpu::TextureFormat::Bc4RUnorm),
            declaration(BC5, wgpu::TextureFormat::Bc5RgUnorm),
        ]
    }
    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let mut runtime = ProgramRuntime::new(
            context.context.device().clone(),
            context.context.submission().clone(),
            AllocationBudget(1 << 22),
        );
        let encoder =
            PageEncoder::build(&mut runtime, &context.targets, vec![spec()]).map_err(failure)?;
        Ok(Box::new(Feature {
            targets: context.targets.clone(),
            shared: self.0.clone(),
            encoder: Arc::new(encoder),
            runtime: Arc::new(Mutex::new(runtime)),
        }))
    }
}
impl FrameFeature for Feature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }
    fn plan(
        &self,
        _: &mut Vec<worldrunner_render_post::PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let current = Publications::current().ok_or_else(|| failure("no frame publication"))?;
        let mut shared = self.shared.lock().unwrap();
        let key = shared.options.key;
        let fill = shared.options.fill || shared.options.fault == Fault::Unstaged;
        let pages = shared
            .options
            .second_key
            .map_or_else(|| vec![key], |second| vec![key, second]);
        let plan = shared
            .arrays
            .begin(
                &current,
                |_| PageRequest {
                    pages,
                    requirements: Vec::new(),
                },
                &self.targets,
            )
            .map_err(failure)?;
        shared.active = !plan.pages().is_empty();
        shared.pages = plan
            .pages()
            .iter()
            .map(|(key, layer, _)| (*key, *layer))
            .collect();
        let writes = plan
            .pages()
            .iter()
            .flat_map(|(_, layer, _)| {
                (0..MIPS).flat_map(move |mip| {
                    [SOURCE, BC4, BC5]
                        .into_iter()
                        .filter(move |name| *name != SOURCE || fill)
                        .map(move |name| worldrunner_render_post::ResourceRef {
                            name,
                            version: 0,
                            mip,
                            layer: *layer,
                        })
                })
            })
            .collect::<Vec<_>>();
        let reads = if fill {
            Vec::new()
        } else {
            (0..MIPS)
                .map(|mip| worldrunner_render_post::ResourceRef {
                    name: SOURCE,
                    version: 0,
                    mip,
                    layer: 0,
                })
                .collect::<Vec<_>>()
        };
        if !writes.is_empty() || !reads.is_empty() {
            self.targets.plan_prepared(&reads, &writes, views)?;
        }
        Ok(self.declare())
    }
    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Frame {
            targets: self.targets.clone(),
            shared: self.shared.clone(),
            encoder: self.encoder.clone(),
            runtime: self.runtime.clone(),
        }))
    }
}
struct Frame {
    targets: GameTargets,
    shared: Arc<Mutex<Shared>>,
    encoder: Arc<PageEncoder>,
    runtime: Arc<Mutex<ProgramRuntime>>,
}
impl PreparedFeature for Frame {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let shared = self.shared.lock().unwrap();
        let options = shared.options;
        let pages = shared.pages.clone();
        if !shared.active {
            return Ok(());
        }
        drop(shared);
        if options.fill {
            for &(key, layer) in &pages {
                self.fill(context, key, layer)?;
            }
        }
        if options.fault == Fault::Unstaged {
            return self
                .encode_page(context, pages[0].1, pages[0].1)
                .map(|_| ());
        }
        let owner = Publications::current().ok_or_else(|| failure("no frame publication"))?;
        for (key, layer) in pages {
            let page_layer = if options.fault == Fault::BadLayer {
                3
            } else {
                layer
            };
            let source_layer = if options.second_key.is_some() {
                layer
            } else {
                0
            };
            let writes = self.encode_page(context, page_layer, source_layer)?;
            self.shared
                .lock()
                .unwrap()
                .arrays
                .record(owner.clone(), PageWork::Page(key), &writes, &self.targets)
                .map_err(failure)?;
        }
        Ok(())
    }
    fn draw(
        &self,
        _: &DrawContext,
        _: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}
impl Frame {
    fn encode_page(
        &self,
        context: &mut PrepareContext<'_>,
        page_layer: u32,
        source_layer: u32,
    ) -> Result<Vec<worldrunner_render_scene::compositor::PageWrite>, FrameError> {
        self.encoder
            .prepare(
                &mut self.runtime.lock().unwrap(),
                context,
                &self.targets,
                page_layer,
                source_layer,
            )
            .map_err(failure)
    }

    fn fill(
        &self,
        context: &mut PrepareContext<'_>,
        key: u32,
        layer: u32,
    ) -> Result<(), FrameError> {
        for mip in 0..MIPS {
            let size = (EXTENT[0] >> mip).max(1);
            let value = key + mip * 31;
            let source = FILL.replace("VALUE", &value.to_string());
            let program = StageProgram::new(
                StageModule {
                    source: StageSource::Wgsl(source.into()),
                    entry_point: "fill".into(),
                    kind: StageKind::Compute,
                },
                StageDeclarations::default(),
            )
            .map_err(failure)?
            .with_reflected_resources(|name, kind| match name {
                "out" => Ok((
                    BindingSource::Engine(EngineSemantic::named("encoder.fill")),
                    kind,
                )),
                _ => Err(format!("unexpected binding {name}")),
            })
            .map_err(failure)?;
            let mut runtime = self.runtime.lock().unwrap();
            let compute = runtime.compute_program(&program).map_err(failure)?;
            let import = self.targets.import_level(
                SOURCE,
                EngineSemantic::named("encoder.fill"),
                GameLevel { layer, mip },
                LevelAccess::Storage,
            )?;
            let dispatch = runtime
                .prepare_imported_dispatch(&ImportedDispatch {
                    program: &compute,
                    bindings: &[],
                    imports: &[import],
                    groups: [size, size, 1],
                    owners: &[],
                })
                .map_err(failure)?;
            let write = worldrunner_render_post::ResourceRef {
                name: SOURCE,
                version: 0,
                mip,
                layer,
            };
            context.record_prepared(
                "encoder source fill",
                PreparedAccess {
                    reads: &[],
                    writes: std::slice::from_ref(&write),
                },
                Box::new(dispatch),
            )?;
        }
        Ok(())
    }
}
fn failure(error: impl std::fmt::Display) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "page encoder test",
        reason: error.to_string(),
    }
}
fn setup(options: Options) -> (Arc<Mutex<Shared>>, Rig) {
    let shared = Arc::new(Mutex::new(Shared {
        arrays: PageArrays::new(PageArraysDescription {
            page_slots: 2,
            page_targets: vec![BC4, BC5],
            source_layers: 0,
            source_targets: Vec::new(),
            requirement_targets: Vec::new(),
        }),
        options,
        pages: Vec::new(),
        active: false,
    }));
    let passes = GamePasses::new().with(Arc::new(Factory(shared.clone())));
    let rig = Rig::with_features(
        &quad_scene(),
        SIZE,
        wgpu::Features::TEXTURE_COMPRESSION_BC,
        |settings| settings.game_passes = passes,
    );
    (shared, rig)
}
fn failure_unwrap<T>(value: Result<T, FrameError>) -> T {
    value.unwrap()
}

#[test]
fn encoder_round_trips_eight_and_sixteen_byte_blocks_across_mips() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (shared, mut rig) = setup(Options {
        fill: true,
        key: 93,
        second_key: None,
        fault: Fault::None,
    });
    failure_unwrap(rig.render());
    let targets = rig.renderer.game_targets();
    for (name, format, bytes) in [
        (BC4, wgpu::TextureFormat::Bc4RUnorm, 8usize),
        (BC5, wgpu::TextureFormat::Bc5RgUnorm, 16usize),
    ] {
        let texture = targets.texture(name).unwrap();
        assert_eq!(texture.format(), format);
        for mip in 0..MIPS {
            let blocks = read_compressed(&rig, &texture, mip, 0);
            let blocks_match = blocks.chunks_exact(bytes).all(|block| {
                let first = u8::try_from(93 + mip * 31).unwrap();
                let second = if name == BC4 { first } else { first + 17 };
                block[0] == first
                    && block[1] == first
                    && (name == BC4 || (block[8] == second && block[9] == second))
            });
            assert!(blocks_match, "{name} mip {mip}: {blocks:?}");
        }
    }
    assert_eq!(shared.lock().unwrap().arrays.published_slot(93), None);
    rig.render().unwrap();
    assert_eq!(shared.lock().unwrap().arrays.published_slot(93), Some(0));
}
fn read_compressed(rig: &Rig, texture: &wgpu::Texture, mip: u32, layer: u32) -> Vec<u8> {
    let width = (texture.width() >> mip).max(1);
    let height = (texture.height() >> mip).max(1);
    let block_bytes = texture.format().block_copy_size(None).unwrap();
    let row = width.div_ceil(4) * block_bytes;
    let pitch =
        row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = rig.context.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("encoder block readback"),
        size: u64::from(pitch * height.div_ceil(4)),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let mut commands = rig
        .context
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    commands.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: mip,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: Some(height.div_ceil(4)),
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
        .submit_commands([commands.finish()])
        .unwrap()
        .index()
        .unwrap();
    let raw = rig.read_buffer(&buffer);
    raw.chunks_exact(pitch as usize)
        .flat_map(|row| {
            row[..(width.div_ceil(4) * block_bytes) as usize]
                .iter()
                .copied()
        })
        .collect()
}

#[test]
fn staged_source_is_encoded_and_cancelled_page_work_is_offered_again() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (shared, mut rig) = setup(Options {
        fill: true,
        key: 41,
        second_key: None,
        fault: Fault::None,
    });
    rig.render_cancelled().unwrap();
    assert_eq!(shared.lock().unwrap().arrays.published_slot(41), None);
    rig.render().unwrap();
    rig.render().unwrap();
    assert_eq!(shared.lock().unwrap().arrays.published_slot(41), Some(0));
    let texture = rig.renderer.game_targets().texture(BC4).unwrap();
    assert!(
        read_compressed(&rig, &texture, 0, 0)
            .chunks_exact(8)
            .all(|block| block[0] == 41)
    );
}

#[test]
fn refusal_for_wrong_layer_stages_no_encoder_work() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (_, mut rig) = setup(Options {
        fill: true,
        key: 1,
        second_key: None,
        fault: Fault::BadLayer,
    });
    let error = rig.render().unwrap_err();
    assert!(error.to_string().contains("page layer 3"), "{error}");
    assert!(!rig.renderer.game_targets().is_mip_written(BC4, 0, 0));
}

#[test]
fn planned_but_unstaged_source_is_refused_without_recording_work() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (_, mut rig) = setup(Options {
        fill: false,
        key: 7,
        second_key: None,
        fault: Fault::Unstaged,
    });
    let error = rig.render().unwrap_err();
    assert!(
        error.to_string().contains("planned but not staged"),
        "{error}"
    );
    let targets = rig.renderer.game_targets();
    assert!(!targets.is_mip_written(SOURCE, 0, 0));
    assert!(!targets.is_mip_written(BC4, 0, 0));
}

#[test]
fn uncompressed_destination_and_wrong_mip_chain_are_refused_at_build() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (_, rig) = setup(Options {
        fill: false,
        key: 8,
        second_key: None,
        fault: Fault::None,
    });
    let targets = rig.renderer.game_targets();
    let mut runtime = ProgramRuntime::new(
        rig.context.device().clone(),
        rig.context.submission().clone(),
        AllocationBudget(1 << 22),
    );
    let mut uncompressed = spec();
    uncompressed.outputs = vec![PageEncoderOutput {
        binding: "encoder.output4",
        target: SOURCE,
    }];
    assert!(matches!(
        PageEncoder::build(&mut runtime, &targets, vec![uncompressed]),
        Err(PageEncoderError::DestinationFormat { target: SOURCE, .. })
    ));
    let mut wrong_mips = spec();
    wrong_mips.mips.pop();
    assert!(matches!(
        PageEncoder::build(&mut runtime, &targets, vec![wrong_mips]),
        Err(PageEncoderError::MipCount { target: BC4, .. })
    ));
}

#[test]
fn page_encoder_missing_binding_is_rejected() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (_, rig) = setup(Options {
        fill: false,
        key: 1,
        second_key: None,
        fault: Fault::None,
    });
    let mut runtime = ProgramRuntime::new(
        rig.context.device().clone(),
        rig.context.submission().clone(),
        AllocationBudget(1 << 22),
    );
    let mut config = spec();
    config.outputs[0].binding = "encoder.absent";
    assert!(matches!(
        PageEncoder::build(&mut runtime, &rig.renderer.game_targets(), vec![config]),
        Err(PageEncoderError::MissingBinding {
            target: BC4,
            binding: "encoder.absent"
        })
    ));
}

#[test]
fn previously_submitted_source_level_is_accepted_without_current_write() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (shared, mut rig) = setup(Options {
        fill: true,
        key: 53,
        second_key: None,
        fault: Fault::None,
    });
    rig.render().unwrap();
    shared.lock().unwrap().options = Options {
        fill: false,
        key: 101,
        second_key: None,
        fault: Fault::None,
    };
    rig.render().unwrap();
    let texture = rig.renderer.game_targets().texture(BC4).unwrap();
    for mip in 0..MIPS {
        let value = 53 + mip * 31;
        assert_compressed_value(&rig, &texture, mip, 1, u8::try_from(value).unwrap());
    }
}

#[test]
fn same_frame_encodes_keep_distinct_source_layer_contents() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (_, mut rig) = setup(Options {
        fill: true,
        key: 47,
        second_key: Some(139),
        fault: Fault::None,
    });
    rig.render().unwrap();
    let texture = rig.renderer.game_targets().texture(BC4).unwrap();
    assert_compressed_value(&rig, &texture, 0, 0, 47);
    assert_compressed_value(&rig, &texture, 0, 1, 139);
    assert_ne!(
        read_compressed(&rig, &texture, 0, 0),
        read_compressed(&rig, &texture, 0, 1)
    );
}

fn assert_compressed_value(rig: &Rig, texture: &wgpu::Texture, mip: u32, layer: u32, value: u8) {
    let blocks = read_compressed(rig, texture, mip, layer);
    assert!(
        blocks
            .chunks_exact(8)
            .all(|block| block[0] == value && block[1] == value),
        "mip {mip}, layer {layer}, expected {value}: {blocks:?}"
    );
}
