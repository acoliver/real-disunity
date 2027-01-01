//! Shadow casters that need no fragment work draw through a program with no fragment stage, so
//! their depth test and write can happen before any fragment runs. Which stage a batch records
//! with is read from the walk a cascade records, and the depth a depth-only caster writes is
//! compared with the depth of the same scene drawn through the coverage test.

use std::collections::BTreeSet;

use glam::Mat4;
use wgpu::TextureFormat;
use worldrunner_render_plan::{
    RenderScene, SceneFadeBand, SceneFadeCoverage, SceneFadeDirection, SceneGeometry, SceneParts,
    SceneResources, SceneTexture, TexelFormat, TextureColorSpace, TextureHandle,
};

use super::Rig;
use super::casters::{capture, cascades, settings};
use super::scenes::{Alpha, Sampling, Spec, material, scene};
use crate::dynamic::capture_tests::context;

const COVERAGE_TEST: &str = "fs_depth_opaque";
const ALPHA_TEST: &str = "fs_depth_masked";

fn entries(values: &[Option<&str>]) -> BTreeSet<Option<String>> {
    values
        .iter()
        .map(|value| value.map(str::to_owned))
        .collect()
}

/// The fragment entry points the casters of `source` draw with in the cascade that covers every
/// card.
fn caster_entries(source: &RenderScene) -> BTreeSet<Option<String>> {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines = crate::renderer::ScenePipelines::new(
        context.device(),
        crate::renderer::ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let mut rig = Rig::moving(&context, &pipelines, source, false);
    let sampling = worldrunner_render_plan::SceneShadowSampling::default();
    let live = crate::shadows::object_casters(&pipelines, settings(), sampling);
    rig.gpu
        .flush_instances(context.device(), context.submission())
        .unwrap();
    rig.gpu.caster_fragment_entries(&live, all_cards())
}

fn all_cards() -> crate::draw::ShadowCascade {
    crate::draw::ShadowCascade {
        index: 0,
        matrix: cascades()[0].0,
    }
}

fn opaque(double_sided: bool) -> Spec {
    Spec {
        double_sided,
        ..Spec::default()
    }
}

/// Opaque cards that no coverage, card mask or fade can drop a fragment of cast without a
/// fragment stage, single and double sided alike.
#[test]
fn whole_opaque_casters_draw_without_a_fragment_stage() {
    assert_eq!(
        caster_entries(&scene(&[opaque(false), opaque(true)])),
        entries(&[None])
    );
}

/// A cutout keeps its alpha test, and an impostor keeps the coverage test its atlas fade needs.
#[test]
fn cutouts_and_impostors_keep_their_fragment_stage() {
    let cutout = Spec {
        alpha: Alpha::Cutout,
        double_sided: true,
        ..Spec::default()
    };
    let impostor = Spec {
        sampling: Sampling::Impostor,
        ..Spec::default()
    };
    assert_eq!(
        caster_entries(&scene(&[cutout])),
        entries(&[Some(ALPHA_TEST)])
    );
    assert_eq!(
        caster_entries(&scene(&[impostor])),
        entries(&[Some(COVERAGE_TEST)])
    );
    assert_eq!(
        caster_entries(&scene(&[opaque(false), cutout, impostor])),
        entries(&[None, Some(ALPHA_TEST), Some(COVERAGE_TEST)])
    );
}

/// `source` with the placement `faded` fading over a band, which every material of the batch it
/// is in then casts through the coverage test for.
fn with_fade_band(source: &RenderScene, faded: usize) -> RenderScene {
    let band = SceneFadeBand::new(1_000, 9_000).unwrap();
    let objects = source
        .geometry()
        .objects()
        .iter()
        .enumerate()
        .map(|(index, object)| {
            if index == faded {
                object.with_fade(band)
            } else {
                *object
            }
        })
        .collect();
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry: SceneGeometry::new(source.geometry().meshes().to_vec(), objects).unwrap(),
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

/// A placement that fades over a band of its own drops fragments by distance, so the batch it is
/// in keeps the coverage test, and a batch of placements without a band does not.
#[test]
fn a_placement_fade_band_keeps_the_coverage_test_for_its_batch_only() {
    let plain = scene(&[opaque(false), opaque(true)]);
    assert_eq!(caster_entries(&plain), entries(&[None]));
    assert_eq!(
        caster_entries(&with_fade_band(&plain, 1)),
        entries(&[None, Some(COVERAGE_TEST)])
    );
    assert_eq!(
        caster_entries(&with_fade_band(&scene(&[opaque(false)]), 0)),
        entries(&[Some(COVERAGE_TEST)])
    );
}

/// `source` whose first material fades `direction` over a threshold grid of one texel at full
/// value, which `direction` keeps or drops at zero distance.
fn with_threshold_fade(source: &RenderScene, direction: SceneFadeDirection) -> RenderScene {
    let mut textures = source.resources().textures().to_vec();
    let grid = TextureHandle::from_raw(u32::try_from(textures.len()).unwrap());
    textures.push(SceneTexture::Texels {
        format: TexelFormat::R8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![255].into(),
    });
    let faded = material(opaque(false))
        .with_fade_direction(direction)
        .with_fade_coverage(SceneFadeCoverage::Threshold {
            texture: grid,
            jitter_pixels: [0, 0],
        });
    source
        .with_resources(
            SceneResources::new(textures, vec![faded]).unwrap(),
            source.geometry().clone(),
            source.effects().cloned(),
        )
        .unwrap()
}

/// A fade that keeps fragments above the threshold drops the texels at full value even where no
/// band applies, which the others do not, so only it keeps the coverage test.
#[test]
fn a_keeping_threshold_fade_keeps_the_coverage_test() {
    let source = scene(&[opaque(false)]);
    assert_eq!(
        caster_entries(&with_threshold_fade(&source, SceneFadeDirection::Keep)),
        entries(&[Some(COVERAGE_TEST)])
    );
    for direction in [
        SceneFadeDirection::Inclusive,
        SceneFadeDirection::Complement,
    ] {
        assert_eq!(
            caster_entries(&with_threshold_fade(&source, direction)),
            entries(&[None]),
            "{direction:?}"
        );
    }
}

/// The depth a depth-only caster writes is the depth the coverage test writes for the same cards,
/// in every cascade of the casters capture, and neither map is empty where cards are.
#[test]
fn depth_only_casters_write_the_depth_the_coverage_test_writes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let pipelines = crate::renderer::ScenePipelines::new(
        device,
        crate::renderer::ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let source = scene(&[opaque(false), opaque(true), opaque(false), opaque(true)]);
    let mut rig = Rig::moving(&context, &pipelines, &source, false);
    let sampling = worldrunner_render_plan::SceneShadowSampling::default();
    let depth_only = crate::shadows::object_casters(&pipelines, settings(), sampling);
    let tested = crate::shadows::object_casters(&pipelines, settings(), sampling);
    tested.keep_fragments_for_test();
    rig.gpu.prepare_object_context(&depth_only).unwrap();
    rig.gpu.prepare_object_context(&tested).unwrap();
    for (index, (matrix, name, covers)) in cascades().into_iter().enumerate() {
        let cascade = crate::draw::ShadowCascade {
            index: u32::try_from(index).unwrap(),
            matrix,
        };
        let group = light_group(&context, &pipelines, &rig, matrix);
        let new = capture(&mut rig, &depth_only, cascade, &group);
        let old = capture(&mut rig, &tested, cascade, &group);
        assert_eq!(new.drawn, old.drawn, "cascade {name}");
        let (fresh, kept) = (
            rig.gpu.caster_fragment_entries(&depth_only, cascade),
            rig.gpu.caster_fragment_entries(&tested, cascade),
        );
        if covers {
            assert!(
                new.drawn != new.untouched,
                "cascade {name}: no card reached the map"
            );
            assert_eq!(fresh, entries(&[None]), "cascade {name}");
            assert_eq!(kept, entries(&[Some(COVERAGE_TEST)]), "cascade {name}");
        } else {
            assert!(fresh.is_empty() && kept.is_empty(), "cascade {name}");
        }
    }
}

fn light_group(
    context: &crate::device::GpuContext,
    pipelines: &crate::renderer::ScenePipelines,
    rig: &Rig<'_>,
    matrix: Mat4,
) -> wgpu::BindGroup {
    let buffer = worldrunner_render_gpu::resource::upload_buffer(
        context.device(),
        context.submission().census(),
        "depth only caster frame",
        wgpu::BufferUsages::UNIFORM,
        &crate::shadows::light_frame(&rig.frame, matrix).to_bytes(),
    )
    .unwrap();
    crate::draw::decals::empty_group(context.device(), pipelines.frame_layout(), &buffer)
}
