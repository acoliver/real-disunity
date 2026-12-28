//! Refusal boundaries for streamed terrain chunk draws.
use super::fixture::{self, Rig};
use super::source_chunk_draws::{self as draws, ChunkSelection, Step};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{FrameConfig, FrameError, FrameFeature, PrepareContext};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::Import;
use worldrunner_render_scene::compositor::{
    GameBuild, GameDraw, GameFeatureFactory, GameFramePlan, GamePassSource, GamePasses,
    GamePlanView, ReadyDraw, RecordedPass, StockReplacement, TargetDeclaration,
};
use worldrunner_render_scene::geometry::VERTEX_STRIDE;
use worldrunner_render_scene::wgpu;

#[derive(Clone, Copy)]
enum Refusal {
    AttributeBoundary,
    ReadingSemantic,
}

struct RefusalFactory {
    mode: Refusal,
    error: Arc<Mutex<Option<FrameError>>>,
}

impl GameFeatureFactory for RefusalFactory {
    fn name(&self) -> &'static str {
        draws::NAME
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        Vec::new()
    }

    fn replaces_stock(&self) -> StockReplacement {
        StockReplacement::NONE
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let result = match self.mode {
            Refusal::AttributeBoundary => Self::attribute_boundary(build),
            Refusal::ReadingSemantic => Self::reading_semantic(build),
        };
        *self.error.lock().unwrap() = result.err();
        Ok(build.game_pass_source(EmptySource))
    }
}

impl RefusalFactory {
    fn attribute_boundary(build: &GameBuild<'_>) -> Result<(), FrameError> {
        let accepted = attribute(VERTEX_STRIDE - 8);
        if let Err(error) = draws::chunk_draw(&build.resources, vec![accepted]) {
            return Err(FrameError::FeaturePreparation {
                feature: draws::NAME,
                reason: format!("exact attribute boundary was refused: {error}"),
            });
        }
        let refused = attribute(VERTEX_STRIDE - 7);
        draws::chunk_draw(&build.resources, vec![refused]).map(|_| ())
    }

    fn reading_semantic(build: &GameBuild<'_>) -> Result<(), FrameError> {
        let chunk = draws::chunk_draw(&build.resources, vec![draws::position_attribute()])?;
        let (program, layout) = draws::test_program_and_layout(&build.resources);
        let ordinary = GameDraw::fullscreen(
            draws::NAME,
            build.resources.clone(),
            program,
            layout,
            Vec::<Import>::new(),
        )?;
        let semantic = EngineSemantic::named("layout lacks this texture");
        let resource = worldrunner_render_post::ResourceRef::new("unmapped texture");
        let chunk_error = match chunk.reading(vec![(semantic.clone(), resource)]) {
            Err(error) => error,
            Ok(_) => {
                return Err(FrameError::FeaturePreparation {
                    feature: draws::NAME,
                    reason: "chunk reading unexpectedly accepted an absent semantic".into(),
                });
            }
        };
        let ordinary_error = match ordinary.reading(vec![(semantic, resource)]) {
            Err(error) => error,
            Ok(_) => {
                return Err(FrameError::FeaturePreparation {
                    feature: draws::NAME,
                    reason: "ordinary reading unexpectedly accepted an absent semantic".into(),
                });
            }
        };
        if chunk_error.to_string() != ordinary_error.to_string() {
            return Err(FrameError::FeaturePreparation {
                feature: draws::NAME,
                reason: "chunk reading refusal differs from GameDraw::reading".into(),
            });
        }
        Err(chunk_error)
    }
}

struct EmptySource;

impl GamePassSource for EmptySource {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        Ok(GameFramePlan::default())
    }

    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        Ok(Vec::new())
    }

    fn finish(&mut self, _: &mut PrepareContext<'_>, _: &[RecordedPass]) {}
}

fn attribute(offset: u64) -> wgpu::VertexAttribute {
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset,
        shader_location: 0,
    }
}

fn refused_build(mode: Refusal) -> Option<FrameError> {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let error = Arc::new(Mutex::new(None));
    let mut rig = Rig::new(&fixture::quad_scene(), fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(RefusalFactory {
            mode,
            error: error.clone(),
        }));
    });
    rig.render().unwrap();
    error.lock().unwrap().take()
}

fn assert_feature_refusal(error: Option<FrameError>, expected: &str) {
    match error {
        Some(FrameError::FeaturePreparation { feature, reason }) => {
            assert_eq!(feature, draws::NAME);
            assert_eq!(reason, expected);
        }
        Some(error) => panic!("unexpected error: {error}"),
        None => panic!("expected a GameChunkDraws refusal"),
    }
}

#[test]
fn an_attribute_ending_on_the_vertex_stride_is_accepted_and_one_past_it_is_refused() {
    assert_feature_refusal(
        refused_build(Refusal::AttributeBoundary),
        "a chunk vertex attribute extends past the terrain vertex stride",
    );
}

#[test]
fn wrong_imports_are_refused_and_the_kept_draws_stay_usable() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    check_import_refusal(draws::CCW);
}

#[test]
fn wrong_state_and_import_refusal_preserve_the_last_good_chunk_cache() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    check_import_refusal(wgpu::FrontFace::Cw);
}

fn check_import_refusal(front_face: wgpu::FrontFace) {
    let valid = Step {
        blue: false,
        chunks: ChunkSelection::Full,
        wrong_import: false,
        front_face: draws::CCW,
    };
    let refused_step = Step {
        wrong_import: true,
        front_face,
        ..valid
    };
    let steps = vec![valid, refused_step, valid];
    let (mut rig, calls) = draws::rig_for_steps(steps);
    let first = rig.render().expect("the valid initial imports draw");
    assert!(calls.lock().unwrap().counts[0].0 > 0);
    let refused = rig.render();
    assert!(matches!(
        refused,
        Err(FrameError::FeaturePreparation { feature, .. }) if feature == draws::NAME
    ));
    let third = rig.render().expect("a valid import after refusal draws");
    let observed = calls.lock().unwrap();
    assert_eq!(observed.counts.len(), 2);
    assert_eq!(
        observed.counts[1].0, 0,
        "kept geometry survives import refusal"
    );
    let first_pixel = Rig::pixel(&first, 32, 24);
    let third_pixel = Rig::pixel(&third, 32, 24);
    assert!(
        first_pixel[1] > 200,
        "initial chunk draw is green: {first_pixel:?}"
    );
    assert_eq!(
        third_pixel, first_pixel,
        "the restored green group is bound"
    );
}

#[test]
fn reading_refuses_a_semantic_the_layout_lacks() {
    assert_feature_refusal(
        refused_build(Refusal::ReadingSemantic),
        "external layout has no binding for layout lacks this texture",
    );
}
