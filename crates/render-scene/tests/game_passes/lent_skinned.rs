//! Packed and stock-skinned scene levels lent to a game's own draw.
use super::common;
use super::fixture::{Rig, SIZE};
use std::sync::Arc;
use worldrunner_render_plan::{
    AttributeFormat, DeclaredAttribute, DeclaredFormatId, DeclaredVertexFormat, DeclaredVertices,
    MaterialHandle, MeshHandle, RenderScene, SceneAffineMatrix, SceneAlphaMode, SceneGeometry,
    SceneMaterial, SceneMaterialParts, SceneMesh, SceneMeshLod, SceneObject, SceneParts,
    SceneResources, SceneSkeleton, SceneSkinInfluence, SceneSkinPose, SceneTexture, SceneTransform,
    SceneVertex, SkeletonHandle, SkinPoseHandle, TexelFormat, TextureColorSpace,
};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, FrameState,
    GameFeatureId, GamePassId, PassDeclaration, PassEntry, PassSlot, PlanningViews, PrepareContext,
    PreparedFeature, ResourceRef,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
    StorageAccess,
};
use worldrunner_render_program::module::StageDeclarations;
use worldrunner_render_program::runtime::{
    GraphicsProgram, Import, ImportedDraw, ImportedGeometry, ImportedVertexInput,
    PreparedProgramDraw,
};
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::{
    compositor::{
        ColorOutput, FrameSceneMeshes, FrameSceneMeshesHandle, GameBuild, GameFeatureFactory,
        GamePassSpec, GamePasses, GameResources, GameTargets, PassTarget, TargetDeclaration,
        TargetExtent,
    },
    wgpu,
};

const FEATURE: GameFeatureId = GameFeatureId::new("lent-skinned");

const fn game_id(pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: FEATURE,
        pass,
        index,
    }
}

const TARGET: &str = "lent.skinned";
const ENTRY: PassEntry = PassEntry::new(PassSlot::Game(game_id("lent-skinned-scene-input", 0)));
const PACKED_SHADER: &str = "
struct Out { @builtin(position) position: vec4<f32> }
@vertex fn vs(@location(0) position: vec3<f32>) -> Out {
    var out: Out;
    out.position = vec4<f32>(position * vec3<f32>(2.0, 2.0, 1.0), 1.0);
    return out;
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.2, 0.8, 0.2, 1.0); }";
const SKINNED_SHADER: &str = "
@group(0) @binding(0) var<storage, read> palette: array<vec4<f32>>;
const pose_start: u32 = 0u;
struct Out { @builtin(position) position: vec4<f32> }
@vertex fn vs(@location(0) position: vec3<f32>, @location(12) skin: vec2<u32>) -> Out {
    let joint = skin.x & 255u;
    let weight = f32(skin.y & 255u) / 255.0;
    let row = 3u * (pose_start + joint);
    let moved = vec3<f32>(dot(palette[row], vec4<f32>(position, 1.0)),
        dot(palette[row + 1u], vec4<f32>(position, 1.0)),
        dot(palette[row + 2u], vec4<f32>(position, 1.0)));
    var out: Out;
    out.position = vec4<f32>((position + (moved - position) * weight) * vec3<f32>(0.5, 0.5, 1.0), 1.0);
    return out;
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.8, 0.2, 0.2, 1.0); }";

#[derive(Clone, Copy)]
enum DrawKind {
    Packed,
    Skinned,
}

struct LentFactory(DrawKind);

impl GameFeatureFactory for LentFactory {
    fn name(&self) -> &'static str {
        TARGET
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![
            TargetDeclaration::new(TARGET, wgpu::TextureFormat::Rgba8Unorm, TargetExtent::Frame)
                .with_usage(wgpu::TextureUsages::COPY_SRC),
        ]
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let (shader, resources) = match self.0 {
            DrawKind::Packed => (PACKED_SHADER, StageDeclarations::default()),
            DrawKind::Skinned => (
                SKINNED_SHADER,
                StageDeclarations {
                    resources: ResourceLayout::new(vec![ResourceBinding {
                        at: BindingAddress { set: 0, binding: 0 },
                        source: BindingSource::Engine(EngineSemantic::named("game.skin_palette")),
                        visibility: wgpu::ShaderStages::VERTEX,
                        kind: ResourceKind::Storage {
                            access: StorageAccess::ReadOnly,
                            min_size: 0,
                        },
                    }]),
                    constants: Vec::new(),
                },
            ),
        };
        let program = common::graphics(
            &context.resources.runtime(),
            shader,
            "vs",
            "fs",
            resources,
            StageDeclarations::default(),
        );
        Ok(Box::new(LentFeature {
            kind: self.0,
            targets: context.targets.clone(),
            resources: context.resources.clone(),
            meshes: context.scene_meshes.clone(),
            program,
            draw: None,
        }))
    }
}

struct LentFeature {
    kind: DrawKind,
    targets: GameTargets,
    resources: GameResources,
    meshes: FrameSceneMeshesHandle,
    program: GraphicsProgram,
    draw: Option<PreparedProgramDraw>,
}

impl FrameFeature for LentFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let spec = GamePassSpec::new(game_id("lent-skinned-scene-input", 0))
            .at(FrameState::UnderOpaque)
            .writing([ColorOutput::Target(ResourceRef::new(TARGET))]);
        Ok(FeatureDeclaration {
            passes: vec![self.targets.plan_pass(&spec, passes, views)?],
            effects: Vec::new(),
        })
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Self {
            kind: self.kind,
            targets: self.targets.clone(),
            resources: self.resources.clone(),
            meshes: self.meshes.clone(),
            program: self.program.clone(),
            draw: None,
        }))
    }
}

impl LentFeature {
    /// The level's vertex input and imports, after checking what the engine lends for it.
    fn lent(
        &self,
        meshes: &FrameSceneMeshes,
        mesh: MeshHandle,
    ) -> Result<(ImportedVertexInput, Vec<Import>), FrameError> {
        let vertices = meshes.vertex_input(mesh, 0)?;
        match self.kind {
            DrawKind::Packed => {
                assert_eq!(
                    vertices.stride, 16,
                    "packed levels lend their declared 16-byte vertex layout"
                );
                assert_eq!(
                    meshes.declared_unpack(mesh, 0)?,
                    Some([2.0, 2.0, 1.0, 1.0]),
                    "packed levels lend declared unpack values"
                );
                Ok((vertices, Vec::new()))
            }
            DrawKind::Skinned => {
                assert!(
                    vertices
                        .attributes
                        .iter()
                        .any(|attribute| attribute.shader_location == 12),
                    "stock skinned levels lend the skin-word attribute"
                );
                assert_eq!(
                    meshes.skin_pose_start(SkinPoseHandle::from_raw(0)),
                    Some(0),
                    "the pose starts at palette joint zero"
                );
                let palette = meshes
                    .import_skin_palette(EngineSemantic::named("game.skin_palette"))
                    .expect("a posed level lends its skin palette");
                Ok((vertices, vec![palette]))
            }
        }
    }
}

impl PreparedFeature for LentFeature {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let meshes = self.meshes.current()?;
        let mesh = MeshHandle::from_raw(0);
        let (vertices, imports) = self.lent(&meshes, mesh)?;
        let geometry =
            ImportedGeometry::Indexed(meshes.indices(mesh, 0, 0..meshes.index_count(mesh, 0)?)?);
        let target = PassTarget::of(context, ENTRY)?;
        let signature = target
            .signature()
            .map_err(|error| common::program_error(TARGET, &error))?;
        let state = target.render_state(RasterState {
            cull: None,
            front_face: wgpu::FrontFace::Ccw,
            alpha_to_coverage: false,
        });
        let draw = self
            .resources
            .runtime()
            .prepare_imported_draw(
                &ImportedDraw {
                    program: &self.program,
                    state: &state,
                    vertex_inputs: &[vertices],
                    bindings: &[],
                    imports: &imports,
                    sets: &[],
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    geometry: &geometry,
                    instances: 0..1,
                    owners: &[],
                },
                signature,
            )
            .map_err(|error| common::program_error(TARGET, &error))?;
        target.admit(TARGET, &draw)?;
        self.draw = Some(draw);
        Ok(())
    }

    fn draw(
        &self,
        context: &DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        assert_eq!(
            context.entry, ENTRY,
            "the lent level draws in its planned pass"
        );
        if let Some(draw) = &self.draw {
            worldrunner_render_program::record::ProgramPass::new(pass)
                .record(draw, &worldrunner_render_program::record::DrawOffsets::NONE);
        }
        worldrunner_render_post::DrawRecord::none()
    }
}

fn packed_scene() -> RenderScene {
    let positions = [
        [-0.25_f32, -0.25, 0.0],
        [0.25, -0.25, 0.0],
        [0.25, 0.25, 0.0],
        [-0.25, 0.25, 0.0],
    ];
    let bytes = positions
        .iter()
        .flat_map(|position| {
            position
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .chain([0_u8; 4])
        })
        .collect::<Vec<_>>();
    let format = DeclaredVertexFormat {
        name: "packed-test".into(),
        skinned: false,
        stride: 16,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    };
    let mesh = SceneMesh::new(vec![SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: bytes.into(),
            unpack: Some([2.0, 2.0, 1.0, 1.0]),
        },
        vec![0, 1, 2, 0, 2, 3].into(),
        ([-500, -500, 0], [500, 500, 0]),
    )])
    .unwrap();
    scene(vec![mesh], vec![], vec![], vec![format])
}

fn skinned_scene() -> RenderScene {
    let positions = [
        [-500_i64, -500, 0],
        [500, -500, 0],
        [500, 500, 0],
        [-500, 500, 0],
    ];
    let influences = vec![
        SceneSkinInfluence {
            joints: [1, 0, 0, 0],
            weights: [255, 0, 0, 0]
        };
        4
    ];
    let vertices = positions
        .into_iter()
        .map(|p| SceneVertex {
            tangent_micro: None,
            position_millimeters: p,
            normal_micro: [0, 0, 1_000_000],
            texcoord_micro: [0; 2],
        })
        .collect();
    let mesh = SceneMesh::new(vec![
        SceneMeshLod::new(0, vertices, vec![0, 1, 2, 0, 2, 3], None)
            .unwrap()
            .with_skin_influences(SkeletonHandle::from_raw(0), influences)
            .unwrap(),
    ])
    .unwrap();
    let skeleton =
        SceneSkeleton::new(vec![None, Some(0)], vec![SceneAffineMatrix::IDENTITY; 2]).unwrap();
    let shifted = SceneAffineMatrix {
        translation_millimeters: [1_000, 0, 0],
        ..SceneAffineMatrix::IDENTITY
    };
    let pose = SceneSkinPose::new(
        vec![SceneAffineMatrix::IDENTITY, shifted],
        vec![SceneAffineMatrix::IDENTITY; 2],
    )
    .unwrap();
    scene(vec![mesh], vec![skeleton], vec![pose], vec![])
}

fn scene(
    meshes: Vec<SceneMesh>,
    skeletons: Vec<SceneSkeleton>,
    poses: Vec<SceneSkinPose>,
    formats: Vec<DeclaredVertexFormat>,
) -> RenderScene {
    let object = SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    let objects = if poses.is_empty() {
        vec![object]
    } else {
        vec![object.with_skin_pose(SkinPoseHandle::from_raw(0))]
    };
    let geometry = SceneGeometry::new_with_skinning_resources(meshes, objects, skeletons, poses)
        .unwrap()
        .with_declared_formats(formats)
        .unwrap();
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: worldrunner_render_plan::TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: true,
    })
    .unwrap();
    RenderScene::new(SceneParts {
        resources: SceneResources::new(
            vec![SceneTexture::Texels {
                format: TexelFormat::Rgba8Unorm,
                color_space: TextureColorSpace::Linear,
                width: 1,
                height: 1,
                mips: 1,
                bytes: vec![255; 4].into(),
            }],
            vec![material],
        )
        .unwrap(),
        geometry,
        terrain: None,
        effects: None,
    })
    .unwrap()
}

#[test]
fn lent_packed_level_matches_engine_draw() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let passes = GamePasses::new().with(Arc::new(LentFactory(DrawKind::Packed)));
    let mut rig = Rig::new(&packed_scene(), SIZE, |settings| {
        settings.game_passes = passes;
    });
    rig.render().unwrap();
    let image = rig.read(&rig.renderer.game_targets().texture(TARGET).unwrap());
    assert_eq!(
        Rig::pixel(&image, 32, 24),
        [51, 204, 51, 255],
        "packed stride and unpack scale draw the centre pixel"
    );
    assert_eq!(
        Rig::pixel(&image, 2, 2),
        [0, 0, 0, 0],
        "packed quad leaves the outside corner clear"
    );
}

#[test]
fn lent_stock_skinned_level_draws_posed_pixels() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let passes = GamePasses::new().with(Arc::new(LentFactory(DrawKind::Skinned)));
    let mut rig = Rig::new(&skinned_scene(), SIZE, |settings| {
        settings.game_passes = passes;
    });
    rig.render().unwrap();
    let image = rig.read(&rig.renderer.game_targets().texture(TARGET).unwrap());
    assert_eq!(
        Rig::pixel(&image, 48, 24),
        [204, 51, 51, 255],
        "joint-one palette shift covers the posed location"
    );
    assert_eq!(
        Rig::pixel(&image, 32, 24),
        [0, 0, 0, 0],
        "the old bind-pose centre is uncovered after the joint shift"
    );
}
