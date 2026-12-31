use super::*;
use crate::compositor::{ColorDepth, PrefixScene};
use crate::draw::{
    LOCAL_LIGHT_HISTOGRAM_BINS, LocalLightDiagnostics, PendingLocalLightDiagnostics,
};
use crate::view::OrthographicLens;
use worldrunner_render_plan::{SceneBlend, SceneBlendKind};
use worldrunner_render_post::{FrameConfig, Readback, TimingMode, TimingSupport};

mod transactions;

const EDGE: u32 = 9;
const MASK: u32 = 1;

fn view() -> SceneView {
    SceneView::orthographic(
        CameraPose {
            eye_millimeters: [0, 0, 2_000],
            target_millimeters: [0; 3],
        },
        OrthographicLens {
            vertical_half_extent_meters: 0.9,
            near_meters: 0.1,
            far_meters: 10.0,
        },
        [0.0, 1.0, 0.0],
        Viewport {
            width: EDGE,
            height: EDGE,
        },
    )
    .unwrap()
}

fn lamps() -> [SceneLocalLightParts; 4] {
    let broad = SceneLocalLightParts {
        range_millimeters: 2000,
        ..local([1_000_000; 3])
    };
    [
        SceneLocalLightParts {
            range_millimeters: 580,
            ..broad
        },
        SceneLocalLightParts {
            kind: SceneLocalLightKind::Spot(
                SceneSpotCone::new(
                    SceneDirection::new([0, 0, -1_000_000]).unwrap(),
                    15_000,
                    25_000,
                    1_000_000,
                )
                .unwrap(),
            ),
            ..broad
        },
        SceneLocalLightParts {
            layer_mask: 2,
            ..broad
        },
        SceneLocalLightParts {
            position_millimeters: [0, 0, -500],
            ..broad
        },
    ]
}

// The broad lights set the grid bounds to [-2, 2] in X/Y and [-2.5, 2.5] in Z.
// Brute-force the conservative AABB bin test per light, then the geometric tests,
// without reading the packed words or evaluating the shader BRDF.
fn reference(x: u32, y: u32, lights: &[SceneLocalLightParts]) -> [usize; 2] {
    use glam::DVec3;
    let p = DVec3::new((f64::from(x) - 4.0) / 5.0, (4.0 - f64::from(y)) / 5.0, 0.0);
    let origin = DVec3::new(-2.0, -2.0, -2.5);
    let scale = DVec3::new(8.0, 8.0, 6.4);
    let cell = ((p - origin) * scale).floor();
    let mut counts = [0; 2];
    for light in lights {
        let center = DVec3::from_array(
            light
                .position_millimeters
                .map(|v| f64::from(i32::try_from(v).unwrap()) / 1000.0),
        );
        let radius = f64::from(light.range_millimeters) / 1000.0;
        let lo = ((cell - 1.0) / scale) + origin;
        let hi = ((cell + 2.0) / scale) + origin;
        if !((center + radius).cmpge(lo).all() && (center - radius).cmple(hi).all()) {
            continue;
        }
        counts[0] += 1;
        let delta = center - p;
        if light.layer_mask & MASK == 0 || delta.z <= 0.0 || delta.length() >= radius {
            continue;
        }
        if matches!(light.kind, SceneLocalLightKind::Spot(_))
            && delta.normalize().z <= 25_f64.to_radians().cos()
        {
            continue;
        }
        counts[1] += 1;
    }
    counts
}

#[test]
fn gpu_local_light_histograms_match_brute_force_for_opaque_and_alpha() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let base = context();
    let context = pollster::block_on(GpuContext::from_adapter(
        base.adapter().clone(),
        &crate::device::DeviceRequest {
            features: wgpu::Features::TEXTURE_COMPRESSION_BC,
            timing: TimingMode::Optional,
            ..crate::device::DeviceRequest::default()
        },
    ))
    .unwrap();
    let lights = lamps();
    assert_eq!(reference(4, 4, &lights), [4, 2]);
    assert_eq!(reference(8, 8, &lights), [3, 0]);
    assert_eq!(reference(5, 5, &lights), [4, 1]);
    let mut bins = [[0; LOCAL_LIGHT_HISTOGRAM_BINS]; 2];
    for y in 0..EDGE {
        for x in 0..EDGE {
            let [candidates, survivors] = reference(x, y, &lights);
            bins[0][candidates] += 1;
            bins[1][survivors] += 1;
        }
    }
    for alpha in [
        SceneAlphaMode::Opaque,
        SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight)),
    ] {
        let scene = dark_scene(
            alpha,
            vec![placement(SceneTransform::IDENTITY).with_light_layer_mask(MASK)],
            light_set(lights),
        );
        let (_, report) = capture(&context, &scene, true);
        let report = report.unwrap();
        assert_eq!(report.frame_id, 7);
        assert_eq!(report.candidates.bins, bins[0]);
        assert_eq!(report.survivors.bins, bins[1]);
        let candidates = report.candidates.summary().unwrap();
        assert_eq!(
            (candidates.median, candidates.p95, candidates.max),
            (4, 4, 4)
        );
        let survivors = report.survivors.summary().unwrap();
        assert_eq!((survivors.median, survivors.p95, survivors.max), (0, 2, 2));
        assert_eq!(
            report.cpu,
            crate::draw::LocalLightFrameStatistics::from_lights(
                scene.local_lights(),
                32 + 3072 + 4 * 64
            )
        );
    }
}

#[test]
fn gpu_local_light_diagnostics_preserve_native_hdr_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut fixtures: Vec<_> = [
        SceneAlphaMode::Opaque,
        SceneAlphaMode::Mask {
            cutoff_micro: 500_000,
        },
        SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight)),
    ]
    .into_iter()
    .map(|alpha| ("mesh", floor(alpha, light_set(lamps())), view()))
    .collect();
    for (name, card, card_pose) in super::super::merged_metadata::forward_card_fixtures()
        .into_iter()
        .filter(|(name, _, _)| matches!(*name, "flat masked" | "relief opaque"))
    {
        fixtures.push((
            name,
            card,
            SceneView::new(card_pose, camera(), view().viewport()).unwrap(),
        ));
    }
    for terrain in [false, true] {
        use super::super::decals;
        let scene = decals::source(false, terrain)
            .with_decals(vec![decals::decal()])
            .unwrap();
        fixtures.push((
            if terrain {
                "terrain decal"
            } else {
                "mesh decal"
            },
            scene,
            SceneView::new(pose(), camera(), view().viewport()).unwrap(),
        ));
    }
    for (name, scene, view) in fixtures {
        let scene = with_fixture_lights(&scene);
        for samples in crate::msaa_tests::supported_samples(&context) {
            let mut fixture = Fixture::new(&context, &scene, samples);
            let frame = FrameUniform::new(&view, scene.effects()).unwrap();
            let stock = fixture.draw(&frame, None).0;
            let (instrumented, report) = fixture.draw(&frame, Some(7));
            assert!(
                report.unwrap().candidates.summary().is_some(),
                "{name} at {samples}x"
            );
            assert_eq!(stock, instrumented, "{name} at {samples}x");
        }
    }
}

fn with_fixture_lights(scene: &RenderScene) -> RenderScene {
    scene
        .with_resources(
            scene.resources().clone(),
            scene.geometry().clone(),
            Some(
                scene
                    .effects()
                    .cloned()
                    .unwrap_or_else(|| SceneEffects::new(effect_parts()).unwrap()),
            ),
        )
        .unwrap()
        .with_local_lights(light_set(lamps()))
        .unwrap()
}

#[test]
fn disabled_local_light_diagnostics_keep_the_stock_resources() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = floor(SceneAlphaMode::Opaque, light_set(lamps()));
    let mut fixture = Fixture::new(&context, &scene, 1);
    let before = crate::draw::local_light_diagnostics::resource_counts();
    let (stock, report) = fixture.draw(&FrameUniform::new(&view(), scene.effects()).unwrap(), None);
    assert!(report.is_none());
    assert!(stock.chunks_exact(8).any(|pixel| pixel[..6] != [0; 6]));
    assert_eq!(
        crate::draw::local_light_diagnostics::resource_counts(),
        before
    );
    assert!(fixture.pipelines.used_stock_forward_program());
}

struct Fixture<'a> {
    context: &'a GpuContext,
    pipelines: ScenePipelines,
    gpu: SceneGpu,
    target: SceneScheduler,
}

impl<'a> Fixture<'a> {
    fn new(context: &'a GpuContext, scene: &RenderScene, samples: u32) -> Self {
        let device = context.device();
        let pipelines = ScenePipelines::new(
            device,
            ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, samples),
        )
        .unwrap();
        let gpu = upload_scene(device, context.submission(), scene, &pipelines).unwrap();
        let renderer = crate::compositor::FrameRenderer::hdr(
            context,
            [EDGE; 2],
            COLOR_FORMAT,
            samples,
            worldrunner_render_post::ToneMap::Clamp,
            None,
        )
        .unwrap();
        let (color, depth) = crate::offscreen::scheduler::scene_attachments(&renderer).unwrap();
        Self {
            context,
            pipelines,
            gpu,
            target: SceneScheduler {
                renderer,
                color,
                depth,
            },
        }
    }

    fn encode(&mut self, encoder: &mut wgpu::CommandEncoder, frame: &FrameUniform) {
        self.target
            .renderer
            .encoding()
            .encode_scene(
                self.context.device(),
                encoder,
                PrefixScene {
                    gpu: &mut self.gpu,
                    pipelines: &self.pipelines,
                },
                ColorDepth {
                    color: &self.target.color,
                    depth: &self.target.depth,
                },
                *frame,
            )
            .unwrap();
    }

    fn submit(
        &mut self,
        frame: &FrameUniform,
        id: Option<u64>,
    ) -> Option<PendingLocalLightDiagnostics> {
        let device = self.context.device();
        let mut encoder = self.context.submission().begin(device).unwrap();
        let mut token = id.map(|id| {
            self.gpu
                .begin_local_light_diagnostics(device, self.context.adapter(), &mut encoder, id)
                .unwrap()
        });
        self.encode(&mut encoder, frame);
        let pending = token.as_mut().map(|token| {
            self.gpu
                .finish_local_light_diagnostics(device, &mut encoder, token)
                .unwrap()
        });
        encoder.finish().submit().unwrap().index().unwrap();
        pending
    }

    fn pixels(&self) -> Vec<u8> {
        Readback::new(
            self.context.device(),
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new([EDGE; 2], OffscreenTarget::SCENE_FORMAT, 1),
            1_000_000,
        )
        .unwrap()
        .read(
            self.context.device(),
            self.context.submission(),
            self.target.renderer.targets().texture(),
        )
        .unwrap()
    }

    fn draw(
        &mut self,
        frame: &FrameUniform,
        id: Option<u64>,
    ) -> (Vec<u8>, Option<LocalLightDiagnostics>) {
        let pending = self.submit(frame, id);
        let bytes = self.pixels();
        (
            bytes,
            pending.map(|mut p| p.try_read(None).unwrap().unwrap()),
        )
    }
}

fn capture(
    context: &GpuContext,
    scene: &RenderScene,
    enabled: bool,
) -> (Vec<u8>, Option<LocalLightDiagnostics>) {
    let view = view();
    let device = context.device();
    let authority = context.submission();
    let mut fixture = Fixture::new(context, scene, 1);
    let timing = enabled
        && fixture
            .target
            .renderer
            .configure_timing(device, authority, TimingMode::Optional)
            .unwrap()
            == TimingSupport::Supported;
    let mut encoder = authority.begin(device).unwrap();
    let mut token = enabled.then(|| {
        fixture
            .gpu
            .begin_local_light_diagnostics(device, context.adapter(), &mut encoder, 7)
            .unwrap()
    });
    if timing {
        fixture.target.renderer.begin_timing(7).unwrap();
    }
    fixture.encode(
        &mut encoder,
        &FrameUniform::new(&view, scene.effects()).unwrap(),
    );
    if timing {
        fixture.target.renderer.finish_timing(&mut encoder).unwrap();
    }
    let pending = token.as_mut().map(|token| {
        fixture
            .gpu
            .finish_local_light_diagnostics(device, &mut encoder, token)
            .unwrap()
    });
    encoder.finish().submit().unwrap().index().unwrap();
    let bytes = fixture.pixels();
    let timing = timing.then(|| {
        crate::test_support::take_timings(device, 1, || fixture.target.renderer.take_timings())
            .pop()
            .unwrap()
    });
    let report = pending.map(|mut pending| pending.try_read(timing.as_ref()).unwrap().unwrap());
    if let (Some(report), Some(timing)) = (&report, timing) {
        use worldrunner_render_post::{PassId, PassSlot};
        for (slot, duration) in [
            (PassSlot::Opaque, report.opaque_ns),
            (PassSlot::TransparentAlpha, report.alpha_ns),
        ] {
            let mut passes = timing.passes.iter().filter(
                |pass| matches!(pass.pass_id, PassId::Geometry(entry) if entry.slot() == slot),
            );
            assert_eq!(duration, passes.next().and_then(|pass| pass.duration_ns));
            assert!(passes.next().is_none());
        }
    }
    (bytes, report)
}
