//! Game pass sources draw declared vertex geometry and sample exact target mips.
use super::common::FixedPassSourceExt;
use super::fixture::{self, Rig};
use std::sync::Arc;
use worldrunner_render_post::{
    FrameConfig, FrameError, FrameFeature, FrameState, GameFeatureId, GamePassId, PassEntry,
    PassSlot, PrepareContext,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{GraphicsProgram, Import};
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBufferDeclaration, GameBufferUsage, GameBuild, GameDraw, GameFeatureFactory,
    GameLevel, GamePassSpec, GamePasses, GameTargets, LevelAccess, PassTarget, ReadyDraw,
    TargetDeclaration, TargetExtent, VertexGeometry, VertexInputDeclaration,
};
use worldrunner_render_scene::test_support::SceneTestSession;
use worldrunner_render_scene::wgpu;

const PASS_FEATURE: GameFeatureId = GameFeatureId::new("source-geometry");

const fn game_id(pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: PASS_FEATURE,
        pass,
        index,
    }
}

const FEATURE: &str = "source geometry";
const IMAGE: &str = "source.geometry.mips";
const SEMANTIC: &str = "source.geometry.texture";
const COLOUR: &str = "source.geometry.colour";
const ENTRY: PassEntry = PassEntry::new(PassSlot::Game(game_id(
    "source-geometry-final-composite",
    0,
)));
const VERTEX: &str = "@vertex fn vs(@location(0) p: vec2<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(p, 0.0, 1.0); }";

fn stage(
    entry: &str,
    kind: StageKind,
    source: &str,
    declarations: StageDeclarations,
) -> StageProgram {
    StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(source)),
            entry_point: entry.to_owned(),
            kind,
        },
        declarations,
    )
    .unwrap()
}

fn program(
    build: &GameBuild<'_>,
    vertex: &str,
    fragment: &str,
    layout: ResourceLayout,
) -> (
    GraphicsProgram,
    worldrunner_render_program::runtime::ExternalSet,
) {
    let runtime = build.resources.runtime();
    let external = runtime.external_set(layout.clone()).unwrap();
    let vertex = stage(
        "vs",
        StageKind::Vertex,
        vertex,
        StageDeclarations::default(),
    );
    let fragment = stage(
        "fs",
        StageKind::Fragment,
        fragment,
        StageDeclarations {
            resources: layout,
            constants: Vec::new(),
        },
    );
    let program = runtime
        .graphics_program_in(&vertex, &fragment, std::slice::from_ref(&external))
        .unwrap();
    (program, external)
}

fn buffer(
    build: &GameBuild<'_>,
    label: &'static str,
    data: &[u8],
) -> Result<worldrunner_render_scene::compositor::GameBuffer, FrameError> {
    build
        .resources
        .declare_buffer(&GameBufferDeclaration {
            label,
            usage: GameBufferUsage::Vertex,
            contents: data,
        })
        .map_err(|error| FrameError::FeaturePreparation {
            feature: FEATURE,
            reason: error.to_string(),
        })
}

fn raster() -> RasterState {
    RasterState {
        cull: None,
        front_face: wgpu::FrontFace::Ccw,
        alpha_to_coverage: false,
    }
}

struct GeometryFactory {
    strip: bool,
}

impl GameFeatureFactory for GeometryFactory {
    fn name(&self) -> &'static str {
        FEATURE
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let mut draw = geometry_draw(build, self.strip)?;
        let spec = GamePassSpec::new(game_id("source-geometry-final-composite", 0))
            .at(FrameState::Final)
            .writing([ColorOutput::Frame]);
        Ok(
            build.fixed_game_pass_source(vec![spec], move |context: &mut PrepareContext<'_>| {
                let target = PassTarget::of(context, ENTRY)?;
                draw.prepare(context, ENTRY, &target.render_state(raster()), &[])
                    .map(|ready| vec![ready])
            }),
        )
    }
}

fn geometry_draw(build: &GameBuild<'_>, strip: bool) -> Result<GameDraw, FrameError> {
    let (vertex, fragment) = if strip {
        (
            "struct Out { @builtin(position) position: vec4<f32>, @location(0) color: vec4<f32> }; @vertex fn vs(@location(0) p: vec2<f32>, @location(1) color: vec4<f32>, @location(2) offset: vec2<f32>) -> Out { var out: Out; out.position = vec4<f32>(p + offset, 0.0, 1.0); out.color = color; return out; }",
            "@group(0) @binding(0) var<uniform> multiplier: vec4<f32>; @fragment fn fs(@location(0) color: vec4<f32>) -> @location(0) vec4<f32> { return color * multiplier; }",
        )
    } else {
        (
            VERTEX,
            "@group(0) @binding(0) var<uniform> multiplier: vec4<f32>; @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.0, 1.0, 0.0, 1.0) * multiplier; }",
        )
    };
    let (program, layout) = program(build, vertex, fragment, colour_layout());
    let (vertices, topology, vertex_count, instances) = if strip {
        (
            strip_inputs(build)?,
            wgpu::PrimitiveTopology::TriangleStrip,
            4,
            0..2,
        )
    } else {
        (
            triangle_inputs(build)?,
            wgpu::PrimitiveTopology::TriangleList,
            3,
            0..1,
        )
    };
    let colour = uniform_import(build)?;
    GameDraw::vertex_buffer(
        FEATURE,
        build.resources.clone(),
        program,
        VertexGeometry {
            vertices,
            topology,
            vertex_count,
            instances,
        },
        layout,
        vec![colour],
    )
    .map_err(|error| FrameError::FeaturePreparation {
        feature: FEATURE,
        reason: error.to_string(),
    })
}

fn strip_inputs(build: &GameBuild<'_>) -> Result<Vec<VertexInputDeclaration>, FrameError> {
    let positions = [-0.8_f32, -0.6, -0.2, -0.6, -0.8, 0.6, -0.2, 0.6]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let instance = [
        1.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.1, 0.0,
    ]
    .into_iter()
    .flat_map(f32::to_le_bytes)
    .collect::<Vec<_>>();
    Ok(vec![
        VertexInputDeclaration {
            buffer: buffer(build, "strip positions", &positions)?,
            stride: 8,
            step: wgpu::VertexStepMode::Vertex,
            attributes: vec![wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            }],
        },
        VertexInputDeclaration {
            buffer: buffer(build, "strip instances", &instance)?,
            stride: 24,
            step: wgpu::VertexStepMode::Instance,
            attributes: vec![
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 0,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 16,
                    shader_location: 2,
                },
            ],
        },
    ])
}

fn triangle_inputs(build: &GameBuild<'_>) -> Result<Vec<VertexInputDeclaration>, FrameError> {
    let data = [-0.8_f32, -0.7, 0.8, -0.7, 0.0, 0.8]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    Ok(vec![VertexInputDeclaration {
        buffer: buffer(build, "triangle positions", &data)?,
        stride: 8,
        step: wgpu::VertexStepMode::Vertex,
        attributes: vec![wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 0,
        }],
    }])
}

#[test]
fn a_non_indexed_vertex_buffer_draw_covers_its_pixels() {
    let _session = SceneTestSession::acquire();
    let scene = fixture::quad_scene();
    let mut rig = Rig::new(&scene, fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(GeometryFactory { strip: false }));
    });
    let pixels = rig.render().unwrap();
    let inside = Rig::pixel(&pixels, 32, 20);
    let outside = Rig::pixel(&pixels, 2, 2);
    assert!(
        inside[1] > 240 && inside[0] < 10,
        "vertex-buffer green: {inside:?}"
    );
    assert_ne!(
        inside, outside,
        "outside pixel proves the triangle geometry was used"
    );
}

#[test]
fn a_triangle_strip_draws_both_instances_from_its_ranges() {
    let _session = SceneTestSession::acquire();
    let scene = fixture::quad_scene();
    let mut rig = Rig::new(&scene, fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(GeometryFactory { strip: true }));
    });
    let pixels = rig.render().unwrap();
    let strip_only = Rig::pixel(&pixels, 24, 20);
    let second_instance = Rig::pixel(&pixels, 49, 20);
    // (24,20) is in the strip's second triangle, so a triangle list or count 3 misses it.
    assert!(
        strip_only[0] > 240 && strip_only[2] < 10,
        "first red strip instance: {strip_only:?}"
    );
    // (49,20) lies only in instance 1's blue rectangle; an instance range of 0..1 misses it.
    assert!(
        second_instance[2] > 240 && second_instance[0] < 10,
        "second blue instance: {second_instance:?}"
    );
}

fn texture_binding() -> ResourceBinding {
    ResourceBinding {
        at: BindingAddress { set: 0, binding: 0 },
        source: BindingSource::Engine(EngineSemantic::named(SEMANTIC)),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Texture {
            dimension: wgpu::TextureViewDimension::D2,
            sample: wgpu::TextureSampleType::Float { filterable: false },
            multisampled: false,
        },
    }
}

fn texture_declaration() -> TargetDeclaration {
    TargetDeclaration::new(
        IMAGE,
        wgpu::TextureFormat::Rgba8Unorm,
        TargetExtent::Fixed([8, 8]),
    )
    .mips(2)
    .persistent()
}

const FULLSCREEN_VERTEX: &str = "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { let p = array<vec2<f32>, 3>(vec2<f32>(-1.0,-1.0), vec2<f32>(3.0,-1.0), vec2<f32>(-1.0,3.0)); return vec4<f32>(p[i],0.0,1.0); }";
const TRANSFORM_FRAGMENT: &str = "@group(0) @binding(0) var source: texture_2d<f32>; @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(textureLoad(source, vec2<i32>(0,0), 0).rgb * vec3<f32>(0.5,0.5,0.5), 1.0); }";
const SHOW_FRAGMENT: &str = "@group(0) @binding(0) var source: texture_2d<f32>; @fragment fn fs() -> @location(0) vec4<f32> { return textureLoad(source, vec2<i32>(0,0), 0); }";

struct MipFactory {
    alias: bool,
}

impl GameFeatureFactory for MipFactory {
    fn name(&self) -> &'static str {
        FEATURE
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        vec![texture_declaration()]
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let mut fill = fill_draw(build)?;
        let read_mip = u32::from(self.alias);
        let mut middle = texture_draw(build, TRANSFORM_FRAGMENT, read_mip)?;
        let mut show = texture_draw(build, SHOW_FRAGMENT, 1)?;
        let targets = build.targets.clone();
        let specs = mip_specs();
        Ok(
            build.fixed_game_pass_source(specs, move |context: &mut PrepareContext<'_>| {
                prepare_mip_draws(
                    context,
                    &targets,
                    &mut fill,
                    &mut middle,
                    &mut show,
                    read_mip,
                )
            }),
        )
    }
}

fn fill_draw(build: &GameBuild<'_>) -> Result<GameDraw, FrameError> {
    let (program, layout) = program(
        build,
        FULLSCREEN_VERTEX,
        "@group(0) @binding(0) var<uniform> multiplier: vec4<f32>; @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.2,0.4,0.6,1.0) * multiplier; }",
        colour_layout(),
    );
    let colour = uniform_import(build)?;
    GameDraw::fullscreen(
        FEATURE,
        build.resources.clone(),
        program,
        layout,
        vec![colour],
    )
}

fn colour_layout() -> ResourceLayout {
    ResourceLayout::new(vec![ResourceBinding {
        at: BindingAddress { set: 0, binding: 0 },
        source: BindingSource::Engine(EngineSemantic::named(COLOUR)),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Uniform { min_size: 16 },
    }])
}

fn uniform_import(build: &GameBuild<'_>) -> Result<Import, FrameError> {
    let bytes = [1.0_f32, 1.0, 1.0, 1.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let buffer =
        build
            .resources
            .declare_uniforms("unit geometry multiplier", &[16], Some(&[&bytes]))?[0];
    build
        .resources
        .import_buffer(EngineSemantic::named(COLOUR), buffer)
        .map_err(FrameError::from)
}

fn texture_draw(build: &GameBuild<'_>, fragment: &str, mip: u32) -> Result<GameDraw, FrameError> {
    let (program, layout) = program(
        build,
        FULLSCREEN_VERTEX,
        fragment,
        ResourceLayout::new(vec![texture_binding()]),
    );
    GameDraw::fullscreen(
        FEATURE,
        build.resources.clone(),
        program,
        layout,
        Vec::new(),
    )?
    .reading(vec![(
        EngineSemantic::named(SEMANTIC),
        texture_declaration().mip(0, mip),
    )])
}

fn mip_specs() -> Vec<GamePassSpec> {
    vec![
        GamePassSpec::new(game_id("source-geometry-final-composite", 0))
            .at(FrameState::Final)
            .writing([ColorOutput::Target(texture_declaration().mip(0, 0))]),
        // Planning a declared same-mip read/write is rejected before draw preparation.
        GamePassSpec::new(game_id("source-geometry-final-composite", 1))
            .at(FrameState::Final)
            .writing([ColorOutput::Target(texture_declaration().mip(0, 1))])
            .reading_mips([texture_declaration().mip(0, 0)]),
        GamePassSpec::new(game_id("source-geometry-final-composite", 2))
            .at(FrameState::Final)
            .writing([ColorOutput::Frame])
            .reading_mips([texture_declaration().mip(0, 1)]),
    ]
}

fn prepare_mip_draws(
    context: &mut PrepareContext<'_>,
    targets: &GameTargets,
    fill: &mut GameDraw,
    middle: &mut GameDraw,
    show: &mut GameDraw,
    read_mip: u32,
) -> Result<Vec<ReadyDraw>, FrameError> {
    let mut ready = Vec::new();
    for (draw, occurrence) in [(fill, 0), (middle, 1), (show, 2)] {
        let entry = PassEntry::new(PassSlot::Game(game_id(
            "source-geometry-final-composite",
            occurrence,
        )));
        let target = PassTarget::of(context, entry)?;
        let imports = if occurrence == 0 {
            Vec::new()
        } else {
            let mip = if occurrence == 1 { read_mip } else { 1 };
            vec![targets.import_level(
                IMAGE,
                EngineSemantic::named(SEMANTIC),
                GameLevel { layer: 0, mip },
                LevelAccess::Sampled,
            )?]
        };
        ready.push(draw.prepare(context, entry, &target.render_state(raster()), &imports)?);
    }
    Ok(ready)
}

#[test]
fn a_draw_reads_mip_zero_while_it_writes_mip_one() {
    let _session = SceneTestSession::acquire();
    let scene = fixture::quad_scene();
    let mut rig = Rig::new(&scene, fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(MipFactory { alias: false }));
    });
    let pixels = rig.render().unwrap();
    let shown = Rig::pixel(&pixels, 32, 20);
    assert!(
        (75..110).contains(&shown[0])
            && (110..140).contains(&shown[1])
            && (135..165).contains(&shown[2]),
        "mip zero transformed into mip one: {shown:?}"
    );
}

#[test]
fn a_draw_that_reads_the_mip_it_writes_is_refused() {
    let _session = SceneTestSession::acquire();
    let scene = fixture::quad_scene();
    let mut rig = Rig::new(&scene, fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(MipFactory { alias: true }));
    });
    match rig.render() {
        Err(FrameError::FeaturePreparation { feature, reason }) => {
            assert_eq!(feature, FEATURE);
            assert_eq!(
                reason,
                format!(
                    "pass {}: external texture binding {SEMANTIC} aliases a writable attachment",
                    PassEntry::new(PassSlot::Game(game_id(
                        "source-geometry-final-composite",
                        1,
                    )))
                )
            );
        }
        Err(error) => panic!("unexpected refusal: {error}"),
        Ok(_) => panic!("same-mip read and write should be refused"),
    }
    let mut good = Rig::new(&scene, fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(MipFactory { alias: false }));
    });
    let pixels = good.render().unwrap();
    assert!(
        Rig::pixel(&pixels, 32, 20)[0] > 75,
        "following good frame renders mip one"
    );
}
