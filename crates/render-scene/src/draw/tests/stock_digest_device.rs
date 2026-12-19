//! The stock digest's hand enumeration (`stock_digest_contexts`) against the sources the real
//! constructors and lazy specialisations store, on renderers built on the test adapter.
//!
//! Every construction is built at each sampled-texture limit of the configuration set the
//! adapter offers. Rows the adapter cannot reproduce are skipped with their reason: the GL rows
//! (card reject reads the adapter backend), limits above the adapter, and `DepthMode::Prepass`,
//! which no colour pass uses. The comparison covers context names in order, entries, stored
//! text and whether the context writes previous transforms.
use super::*;
use crate::compositor::terms::{CaptureTerm, pipelines_for};
use crate::object::contexts::enumeration::{
    ObjectContextConfig, ObjectEffects, ObjectFrameInputs, ObjectSceneInputs, PayloadFrame,
    ReflectionForward, object_context_sources,
};
use crate::object::contexts::{EntryClass, ObjectContextInputs, object_context_source};
use crate::object::program::Context;
use crate::renderer::depth::DepthMode;
use crate::stock_digest_context_artefacts::{configuration_key, depth_key, entry_key};
use crate::stock_digest_contexts::{
    Construction, DeviceRow, Frame, PRODUCER_NORMAL_BIAS, TodayContext, buildable,
    configuration_set, contexts_of, text_inputs,
};
use crate::stock_digest_tests::digest;
use worldrunner_render_plan::{
    SceneBlendKind, SceneDepthAdoption, SceneDepthFitting, SceneDepthMinimumSpan, SceneDepthSplits,
    SceneSsaoReceiver, SceneSsr,
};

/// Large enough for every screen-space pass the constructions install.
const DIGEST_SIZE: [u32; 2] = [32, 24];

/// Depth fitting for receivers without SSAO or reflections, which need prepass metadata.
const FITTING: SceneDepthFitting = SceneDepthFitting {
    near_step_mm: 100,
    far_step_mm: 1000,
    minimum_span_mm: 1000,
    minimum_span_policy: SceneDepthMinimumSpan::ExtendNear,
    active_maximum_mm: None,
    splits: SceneDepthSplits::Practical {
        lambda_micro: 500_000,
    },
    adoption: SceneDepthAdoption::FrameIndexed {
        latency_frames: 2,
        contraction_frames: 0,
    },
};

/// Each term replay with the name of its gather sibling.
const TERMS: [(&str, &str, CaptureTerm); 6] = [
    ("term_albedo", "term_albedo_gather", CaptureTerm::Albedo),
    (
        "term_sun_visibility",
        "term_sun_visibility_gather",
        CaptureTerm::SunVisibility,
    ),
    (
        "term_direct_diffuse",
        "term_direct_diffuse_gather",
        CaptureTerm::DirectDiffuse,
    ),
    (
        "term_ambient_diffuse",
        "term_ambient_diffuse_gather",
        CaptureTerm::AmbientDiffuse,
    ),
    (
        "term_environment_specular",
        "term_environment_specular_gather",
        CaptureTerm::EnvironmentSpecular,
    ),
    (
        "term_sun_specular",
        "term_sun_specular_gather",
        CaptureTerm::SunSpecular,
    ),
];

type Row = (Construction, DeviceRow, SceneSsaoReceiver, Frame);

/// The receiver scenes without terrain, whose surface the digest's admission does not model:
/// the translucent relief cards pair as `Opposing`, the same cards without translucency as
/// `Front`.
struct Scenes {
    opposing: RenderScene,
    front: RenderScene,
}

impl Scenes {
    fn new() -> Self {
        let opposing = sloped(true).with_terrain(None).unwrap();
        let materials = opposing
            .resources()
            .materials()
            .iter()
            .map(|material| material.with_translucency(0).unwrap())
            .collect();
        let front = RenderScene::new(SceneParts {
            resources: SceneResources::new(opposing.resources().textures().to_vec(), materials)
                .unwrap(),
            geometry: opposing.geometry().clone(),
            terrain: None,
            effects: opposing.effects().cloned(),
        })
        .unwrap();
        Self { opposing, front }
    }

    /// The scene of `layout` with the effects that select `construction`.
    fn authored(&self, construction: Construction, layout: ReceiverLayout) -> RenderScene {
        let scene = match layout {
            ReceiverLayout::Front => &self.front,
            ReceiverLayout::Opposing => &self.opposing,
        };
        scene
            .with_objects_and_effects(
                scene.geometry().objects().to_vec(),
                Some(effects(construction)),
            )
            .unwrap()
    }
}

fn effects(construction: Construction) -> SceneEffects {
    let mut parts = effect_parts();
    if construction.taa_velocity {
        parts.anti_alias = SceneAntiAlias::taa(900_000);
    }
    parts.ssao = construction.ssao.then(crate::ssr::neutral_ao);
    if construction.receivers {
        parts.shadows =
            SceneShadowCascades::camera_splits(vec![12_000, 40_000, 150_000], 300_000).unwrap();
    }
    let mut effects = SceneEffects::new(parts).unwrap();
    if construction.reflections {
        effects = effects.with_ssr(SceneSsr::default()).unwrap();
    }
    if construction.receivers && !construction.ssao && !construction.reflections {
        effects = effects.with_depth_fitting(FITTING).unwrap();
    }
    effects
}

/// One construction's renderers: the frame renderer, the caller's forward pipelines and, with
/// receivers, the shadowed scene and an upload per receiver layout (`Front`, `Opposing`).
struct Built {
    construction: Construction,
    renderer: FrameRenderer,
    base: ScenePipelines,
    shadowed: Option<crate::shadows::ShadowedScene>,
    uploads: Option<[SceneGpu; 2]>,
}

fn build(context: &GpuContext, construction: Construction, scenes: &Scenes) -> Built {
    let device = context.device();
    let opposing = scenes.authored(construction, ReceiverLayout::Opposing);
    let renderer = FrameRenderer::hdr(
        context,
        DIGEST_SIZE,
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        opposing.effects(),
    )
    .unwrap();
    let base = ScenePipelines::new(
        device,
        ScenePipelineOptions {
            ssao: construction.ssao,
            taa_velocity: construction.taa_velocity,
            ..ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1)
        },
    )
    .unwrap();
    let shadowed = construction.receivers.then(|| {
        crate::shadows::ShadowedScene::new(
            context,
            PreparedScene::new(&opposing).unwrap(),
            crate::shadows::DirectionalShadowSettings {
                resolution: 256,
                normal_bias_meters: PRODUCER_NORMAL_BIAS,
                ..super::super::shadow_settings()
            },
            ShadowedTarget {
                velocity: construction.taa_velocity,
                ..ShadowedTarget::new(TextureFormat::Rgba16Float, 1)
            },
        )
        .unwrap()
    });
    let uploads = construction.receivers.then(|| {
        [ReceiverLayout::Front, ReceiverLayout::Opposing].map(|layout| {
            let scene = scenes.authored(construction, layout);
            let gpu = upload_scene(device, context.submission(), &scene, &base).unwrap();
            assert_eq!(gpu.has_transmission(), layout == ReceiverLayout::Opposing);
            gpu
        })
    });
    Built {
        construction,
        renderer,
        base,
        shadowed,
        uploads,
    }
}

/// One context as the renderer stores it.
struct Live {
    name: &'static str,
    context: Context,
}

fn live(name: &'static str, context: Context) -> Live {
    Live { name, context }
}

/// The parent forward of a frame and the contexts that precede it, in `contexts_of` order.
fn live_parent(built: &Built, frame: Frame, out: &mut Vec<Live>) -> ScenePipelines {
    let metadata = built.renderer.ssao.as_ref();
    if let Some(shadowed) = &built.shadowed {
        let base = shadowed.receiver_pipelines_for_test();
        out.push(live("forward_constructed", base.object_context().clone()));
        if let Some((resident, _)) = metadata.and_then(|m| m.geometry.forward.as_ref()) {
            out.push(live(
                "forward_reflection_resident",
                resident.object_context().clone(),
            ));
        }
        return built
            .renderer
            .receiver_pipelines(base, frame.depth)
            .for_depth(frame.depth);
    }
    if metadata.is_some_and(|m| m.geometry.forward.is_some()) {
        out.push(live(
            "forward_constructed",
            built.base.object_context().clone(),
        ));
        return built.renderer.color_pipelines(&built.base, frame.depth);
    }
    built.base.for_depth(frame.depth)
}

/// Every context the renderer stores for one frame, in `contexts_of` order.
fn read_live(
    device: &wgpu::Device,
    built: &Built,
    frame: Frame,
    receiver: SceneSsaoReceiver,
) -> Vec<Live> {
    let mut out = Vec::new();
    let parent = live_parent(built, frame, &mut out);
    // A draw selects the scene's AO receiver, `Nearest` without SSAO (`draw.rs:640-648`).
    let receiver = if built.construction.ssao {
        receiver
    } else {
        SceneSsaoReceiver::Nearest
    };
    let selected = parent.for_receiver(receiver);
    if selected.object_context().id() != parent.object_context().id() {
        out.push(live("gather", selected.object_context().clone()));
    }
    let instrumented = frame
        .diagnostics
        .then(|| selected.local_light_diagnostics_variant());
    if let Some(variant) = &instrumented {
        out.push(live(
            "forward_diagnostics",
            variant.object_context().clone(),
        ));
    }
    out.push(live("forward", parent.object_context().clone()));
    let alpha = instrumented.as_ref().unwrap_or(&selected).alpha_context();
    out.push(live("alpha", alpha.clone()));
    out.push(live("blend", alpha.blend(SceneBlendKind::Straight, false)));
    out.push(live("contour", selected.object_context().contour()));
    live_metadata(device, built, receiver, &mut out);
    out
}

/// The metadata prepasses, the receiver producer, the term replays and the caster.
fn live_metadata(
    device: &wgpu::Device,
    built: &Built,
    receiver: SceneSsaoReceiver,
    out: &mut Vec<Live>,
) {
    let metadata = built.renderer.ssao.as_ref();
    if let Some(metadata) = metadata {
        out.push(live(
            "prepass",
            metadata.geometry.pipelines.object_context().clone(),
        ));
        if let Some(merged) = &metadata.geometry.merged {
            out.push(live("prepass_merged", merged.object_context().clone()));
        }
        if let Some(producer) = &metadata.receiver {
            out.push(live(
                "producer",
                producer.pipelines.object_context().clone(),
            ));
        }
    }
    // Term replays are built per capture (`compositor/terms.rs:91-112`); their text reads only
    // whether a shadow layout is bound and the screen-space state.
    let shadow = built
        .shadowed
        .as_ref()
        .map(|_| crate::scene_metadata::receiver::shadow_layout(device));
    let screen = metadata.map(|m| m.geometry.forward.is_some());
    for (name, gather_name, term) in TERMS {
        let pipelines = pipelines_for(device, term, shadow.as_ref(), screen);
        // A replay draws through `selected_pipelines`, which applies the scene's AO receiver.
        let selected = pipelines.for_receiver(receiver);
        out.push(live(name, pipelines.object_context().clone()));
        if selected.object_context().id() != pipelines.object_context().id() {
            out.push(live(gather_name, selected.object_context().clone()));
        }
    }
    if let Some(shadowed) = &built.shadowed {
        out.push(live("caster", shadowed.object_caster_for_test().clone()));
    }
}

/// Counts and the first lines of every disagreement.
#[derive(Default)]
struct Report {
    compared: usize,
    contexts: usize,
    skipped: std::collections::BTreeMap<String, usize>,
    mismatches: Vec<String>,
    /// Per context name and depth mode, the distinct digests of its pipeline state tables.
    states: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

impl Report {
    fn skip(&mut self, reason: impl Into<String>, rows: usize) {
        *self.skipped.entry(reason.into()).or_default() += rows;
    }

    fn mismatch(&mut self, key: &str, what: &str) {
        self.mismatches.push(format!("{key}: {what}"));
    }

    fn compare(&mut self, key: &str, expected: &[TodayContext], live: &[Live]) {
        self.compared += 1;
        let expected_names: Vec<_> = expected.iter().map(|context| context.name).collect();
        let live_names: Vec<_> = live.iter().map(|context| context.name).collect();
        if expected_names != live_names {
            self.mismatch(
                key,
                &format!(
                    "contexts {} live {}",
                    expected_names.join(","),
                    live_names.join(",")
                ),
            );
            return;
        }
        for (expected, live) in expected.iter().zip(live) {
            self.contexts += 1;
            let name = expected.name;
            if entry_key(expected.entry) != entry_key(live.context.entry()) {
                self.mismatch(key, &format!("{name} entry"));
            }
            if expected.previous_transforms != live.context.writes_previous_transforms() {
                self.mismatch(key, &format!("{name} previous transforms"));
            }
            if let Some(line) = first_difference(&expected.stored, live.context.stored_source()) {
                self.mismatch(key, &format!("{name} text {line}"));
            }
        }
    }

    fn compare_recorded(
        &mut self,
        key: &str,
        enumerated: &[(
            crate::object::contexts::enumeration::ObjectContextId,
            ObjectContextInputs,
            crate::object::contexts::ObjectContextSource,
        )],
        live: &[Live],
    ) {
        let enum_names: Vec<_> = enumerated.iter().map(|(id, _, _)| id.name()).collect();
        let live_names: Vec<_> = live.iter().map(|context| context.name).collect();
        if enum_names != live_names {
            self.mismatch(
                key,
                &format!(
                    "recorded contexts {} live {}",
                    enum_names.join(","),
                    live_names.join(",")
                ),
            );
            return;
        }
        for ((id, enum_inputs, _), live) in enumerated.iter().zip(live) {
            let name = id.name();
            let recorded = live.context.inputs();
            if recorded != *enum_inputs {
                self.mismatch(
                    key,
                    &format!("{name} recorded inputs {recorded:?} != enumerated {enum_inputs:?}"),
                );
            }
            match object_context_source(recorded) {
                Ok(rebuilt) => {
                    let live_entry = EntryClass::of(&live.context.entry());
                    if rebuilt.entry != live_entry {
                        self.mismatch(
                            key,
                            &format!(
                                "{name} recorded entry {:?} != {live_entry:?}",
                                rebuilt.entry
                            ),
                        );
                    }
                    if rebuilt.previous_transforms != live.context.writes_previous_transforms() {
                        self.mismatch(key, &format!("{name} recorded previous transforms"));
                    }
                    if let Some(line) =
                        first_difference(&rebuilt.source, live.context.stored_source())
                    {
                        self.mismatch(key, &format!("{name} recorded text {line}"));
                    }
                }
                Err(refusal) => {
                    self.mismatch(key, &format!("{name} recorded refused: {refusal}"));
                }
            }
        }
    }
}

/// Enumeration inputs matching the scene `effects(construction)` builds for `row`.
fn config_of(construction: Construction, row: &DeviceRow) -> ObjectContextConfig {
    ObjectContextConfig {
        effects: ObjectEffects {
            taa_velocity: construction.taa_velocity,
            ssao: construction.ssao,
            reflections: construction.reflections.then(|| ReflectionForward {
                application_ao: SceneSsr::default().depth_relative_ao,
            }),
            receivers: construction.receivers,
            depth_fitting: construction.receivers
                && !construction.ssao
                && !construction.reflections,
        },
        limits: row.limits.clone(),
        backend: row.backend,
    }
}

fn scene_of(receiver: SceneSsaoReceiver) -> ObjectSceneInputs {
    ObjectSceneInputs {
        ssao_receiver: receiver,
    }
}

fn frame_of(construction: Construction, frame: Frame) -> ObjectFrameInputs {
    ObjectFrameInputs {
        depth: frame.depth,
        diagnostics: frame.diagnostics,
        payload: construction.receivers.then_some(PayloadFrame {
            bias_bits: PRODUCER_NORMAL_BIAS.to_bits(),
            transmission: frame.receiver_layout == ReceiverLayout::Opposing,
        }),
    }
}

/// The first line where two texts differ, or `None` when they are equal.
fn first_difference(expected: &str, live: &str) -> Option<String> {
    if expected == live {
        return None;
    }
    let mut live_lines = live.lines();
    for (index, line) in expected.lines().enumerate() {
        match live_lines.next() {
            Some(other) if other == line => {}
            other => {
                return Some(format!(
                    "line {}: expected {line:?} live {:?}",
                    index + 1,
                    other.unwrap_or("<end>")
                ));
            }
        }
    }
    Some(format!(
        "live continues after line {}",
        expected.lines().count()
    ))
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "compared {} rows ({} contexts), {} mismatches",
            self.compared,
            self.contexts,
            self.mismatches.len()
        )?;
        for (reason, rows) in &self.skipped {
            writeln!(f, "skipped {rows} rows: {reason}")?;
        }
        for mismatch in self.mismatches.iter().take(40) {
            writeln!(f, "MISMATCH {mismatch}")?;
        }
        Ok(())
    }
}

/// Whether the live renderer admits the receivers of `frame`; always with no receivers.
fn live_admitted(device: &wgpu::Device, built: &mut Built, frame: Frame) -> bool {
    let Some(uploads) = &built.uploads else {
        return true;
    };
    let gpu = &uploads[usize::from(frame.receiver_layout == ReceiverLayout::Opposing)];
    built
        .renderer
        .prepare_receiver_gradients(device, gpu, PRODUCER_NORMAL_BIAS)
        .is_ok()
}

/// The rows of one construction at one limit, compared against the live renderer.
fn compare_group(context: &GpuContext, built: &mut Built, rows: &[Row], report: &mut Report) {
    let device = context.device();
    // Pipeline state tables, memoised per context: lazy siblings are cached on their parent.
    let mut states = std::collections::HashMap::new();
    for &(construction, ref row, receiver, frame) in rows {
        let key = configuration_key(construction, row, receiver, frame);
        if row.backend == wgpu::Backend::Gl {
            report.skip("GL: card reject reads the adapter backend", 1);
            continue;
        }
        if frame.depth == DepthMode::Prepass {
            report.skip("no colour pass draws with DepthMode::Prepass", 1);
            continue;
        }
        let live = live_admitted(device, built, frame);
        let enumerated = buildable(construction, row, frame).is_ok();
        if live != enumerated {
            report.mismatch(&key, &format!("admission digest {enumerated} live {live}"));
            continue;
        }
        if !live {
            report.skip("both refuse the receivers", 1);
            continue;
        }
        let expected = match contexts_of(text_inputs(construction, row, receiver, frame)) {
            Ok(list) => list,
            Err(reason) => {
                report.skip(format!("refused: {reason}"), 1);
                continue;
            }
        };
        let stored = read_live(device, built, frame, receiver);
        report.compare(&key, &expected, &stored);
        match object_context_sources(
            &config_of(construction, row),
            scene_of(receiver),
            &frame_of(construction, frame),
        ) {
            Ok(enumerated) => report.compare_recorded(&key, &enumerated, &stored),
            Err(refusal) => {
                report.mismatch(&key, &format!("enumeration refused live row: {refusal}"));
            }
        }
        for context in &stored {
            let table = states.entry(context.context.id()).or_insert_with(|| {
                digest(&crate::stock_digest_state::pipeline_state_bytes(
                    &context.context,
                ))
            });
            report
                .states
                .entry(format!("{} depth={}", context.name, depth_key(frame.depth)))
                .or_default()
                .insert(table.clone());
        }
    }
}

/// The sixteen constructions, in `configuration_set` order.
fn constructions() -> Vec<Construction> {
    let mut out = Vec::new();
    for taa_velocity in [false, true] {
        for ssao in [false, true] {
            for reflections in [false, true] {
                for receivers in [false, true] {
                    out.push(Construction {
                        taa_velocity,
                        ssao,
                        reflections,
                        receivers,
                    });
                }
            }
        }
    }
    out
}

/// Builds every construction at `textures` and compares its rows.
fn compare_limit(scenes: &Scenes, rows: &[Row], textures: u32, report: &mut Report) {
    let context = GpuContext::shared_for_test_with_sampled_textures(
        crate::device::REQUIRED_FEATURES,
        textures,
    )
    .unwrap();
    assert_eq!(
        context
            .device()
            .limits()
            .max_sampled_textures_per_shader_stage,
        textures
    );
    for construction in constructions() {
        let started = std::time::Instant::now();
        let group: Vec<Row> = rows
            .iter()
            .filter(|row| {
                row.0 == construction
                    && row.1.limits.max_sampled_textures_per_shader_stage == textures
            })
            .cloned()
            .collect();
        let mut built = build(&context, construction, scenes);
        compare_group(&context, &mut built, &group, report);
        drop(built);
        eprintln!(
            "tex{textures} {construction:?}: {} rows in {:?}",
            group.len(),
            started.elapsed()
        );
    }
}

#[test]
fn required_gpu_stock_contexts_store_the_enumerated_sources() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let offered = GpuContext::shared_for_test()
        .expect("the stock digest comparison needs the test adapter")
        .device()
        .limits()
        .max_sampled_textures_per_shader_stage;
    let scenes = Scenes::new();
    let rows = configuration_set();
    let mut report = Report::default();
    for textures in [16, 19, 20, 32] {
        if textures > offered {
            let skipped = rows
                .iter()
                .filter(|row| row.1.limits.max_sampled_textures_per_shader_stage == textures)
                .count();
            report.skip(
                format!("{textures} sampled textures exceed the adapter's {offered}"),
                skipped,
            );
            continue;
        }
        compare_limit(&scenes, &rows, textures, &mut report);
    }
    eprintln!("{report}");
    assert!(report.mismatches.is_empty(), "{report}");
    assert!(report.compared > 0, "no row was compared:\n{report}");
    check_pipeline_states(&report);
}

/// Pipeline state is pinned on the adapter's rows only: the state tables are read from live
/// contexts, so they live in their own expectation file, rewritten with the stock digest's
/// `RENDER_SCENE_UPDATE_DIGEST=1`.
fn check_pipeline_states(report: &Report) {
    let lines: Vec<String> = report
        .states
        .iter()
        .map(|(context, tables)| {
            let tables: Vec<&str> = tables.iter().map(String::as_str).collect();
            format!("{context} {}", tables.join(" "))
        })
        .collect();
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("stock_pipeline_state.expected");
    if std::env::var("RENDER_SCENE_UPDATE_DIGEST").is_ok() {
        std::fs::write(&path, lines.join("\n") + "\n")
            .expect("the pipeline state expectation file is writable");
        return;
    }
    let recorded = std::fs::read_to_string(&path)
        .expect("run with RENDER_SCENE_UPDATE_DIGEST=1 to record the pipeline state file");
    let recorded: Vec<&str> = recorded.lines().filter(|line| !line.is_empty()).collect();
    let differing: Vec<String> = lines
        .iter()
        .map(String::as_str)
        .filter(|line| !recorded.contains(line))
        .chain(
            recorded
                .iter()
                .copied()
                .filter(|line| !lines.iter().any(|own| own == line)),
        )
        .map(|line| line.split(' ').take(2).collect::<Vec<_>>().join(" "))
        .collect();
    assert!(
        differing.is_empty(),
        "stock pipeline state differs for: {}",
        differing.join(", ")
    );
}
