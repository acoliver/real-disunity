use super::SceneDepthFitting;
use crate::{
    compositor::FrameRenderer,
    offscreen::OffscreenTarget,
    shadows::sdsm::{AdoptionPolicy, RangeFit, SdsmSettings},
};
use worldrunner_render_plan::{
    SceneAmbient, SceneAntiAlias, SceneCamera, SceneColor, SceneColorGrading, SceneDepthAdoption,
    SceneDepthFitting as AuthoredDepthFitting, SceneDepthMinimumSpan, SceneDepthSplits,
    SceneDirection, SceneEffects, SceneEffectsParts, SceneShadowCascades, SceneSky, SceneSun,
};
use worldrunner_render_post::ToneMap;

const SIZE: [u32; 2] = [17, 11];

// 17x11 pixels at 20 bytes each, 265 R32Float hierarchy texels, and a 224-byte uniform.
const FALLBACK_METADATA_BYTES_17_BY_11: u64 = 17 * 11 * 20 + 265 * 4 + 224;
// 19x13 pixels at 20 bytes each, 346 R32Float hierarchy texels, and a 224-byte uniform.
const FALLBACK_METADATA_BYTES_19_BY_13: u64 = 19 * 13 * 20 + 346 * 4 + 224;

fn fitting_settings() -> SdsmSettings {
    SdsmSettings {
        policy: AdoptionPolicy::SameFrameCapture,
        range: RangeFit {
            near_step: 0.1,
            far_step: 1.0,
            minimum_span: 1.0,
            minimum_span_policy: worldrunner_render_shadow::MinimumSpanPolicy::ExtendNear,
            active_maximum: None,
            split_lambda: 0.5,
            split_policy: worldrunner_render_shadow::SplitPolicy::Practical,
        },
    }
}

fn hdr(context: &crate::device::GpuContext, size: [u32; 2]) -> FrameRenderer {
    FrameRenderer::hdr(
        context,
        size,
        OffscreenTarget::COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        None,
    )
    .expect("HDR scheduler")
}

fn texture_bytes(texture: &wgpu::Texture) -> u64 {
    u64::from(texture.width())
        * u64::from(texture.height())
        * u64::from(
            texture
                .format()
                .block_copy_size(None)
                .expect("sized format"),
        )
}

fn metadata_bytes(metadata: &crate::scene_metadata::SceneMetadata) -> u64 {
    // The fallback owns one depth target and samples the final filter stage directly.
    assert_eq!(metadata.depth, metadata.independent_depth);
    assert_eq!(&metadata.passes.filtered, metadata.passes.occlusion());
    std::iter::once(&metadata.normals)
        .chain(std::iter::once(&metadata.depth))
        .chain(metadata.passes.textures())
        .map(texture_bytes)
        .sum::<u64>()
        + metadata.uniform.size()
}

fn assert_same_handles(
    left: &crate::scene_metadata::SceneMetadata,
    right: &crate::scene_metadata::SceneMetadata,
) {
    assert_eq!(left.size, right.size);
    assert_eq!(left.depth, right.depth);
    assert_eq!(left.independent_depth, right.independent_depth);
    assert_eq!(left.normals, right.normals);
    assert_eq!(left.uniform, right.uniform);
    assert_eq!(left.passes.textures(), right.passes.textures());
    assert_eq!(left.passes.filtered, right.passes.filtered);
}

fn depth_fitting_effects() -> SceneEffects {
    SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: SceneSky::ProceduralHemisphere {
            zenith: SceneColor {
                red: 96,
                green: 148,
                blue: 220,
            },
            horizon: SceneColor {
                red: 208,
                green: 226,
                blue: 240,
            },
        },
        sun: SceneSun {
            direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
            irradiance_micro: 800_000,
        },
        ambient: SceneAmbient {
            sky_irradiance_micro: 200_000,
            ground_irradiance_micro: 80_000,
        },
        shadows: SceneShadowCascades::new(vec![8_000, 32_000], 10_000).unwrap(),
        ssao: None,
        camera: SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 2_000_000,
        },
        grading: SceneColorGrading {
            exposure_micro: 1_000_000,
            contrast_micro: 1_000_000,
            saturation_micro: 1_000_000,
        },
        post: Vec::new(),
        anti_alias: SceneAntiAlias::Disabled,
    })
    .unwrap()
    .with_depth_fitting(AuthoredDepthFitting {
        near_step_mm: 100,
        far_step_mm: 1_000,
        minimum_span_mm: 1_000,
        minimum_span_policy: SceneDepthMinimumSpan::ExtendNear,
        active_maximum_mm: None,
        splits: SceneDepthSplits::Practical {
            lambda_micro: 500_000,
        },
        adoption: SceneDepthAdoption::FrameIndexed {
            latency_frames: 2,
            contraction_frames: 0,
        },
    })
    .unwrap()
}

#[test]
fn resize_keeps_the_old_reducer_inputs_counted_until_rebind() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let next = [19, 13];
    let original = hdr(&context, SIZE);
    let replacement = hdr(&context, next);
    assert!(original.ssao.is_none() && replacement.ssao.is_none());
    let census = context.submission().census();
    // Free capacity also reflects reservations that a live-byte snapshot cannot see.
    census.set_capacity(u64::MAX);
    let initial_free = census.free().unwrap();
    let baseline = census.snapshot();
    let mut state = SceneDepthFitting::new(fitting_settings()).unwrap();
    let first = state.select_metadata(&context, &original, SIZE).unwrap();
    let bound = state.bind(&context, first).unwrap();
    let old_inputs = texture_bytes(&bound.normals) + texture_bytes(bound.passes.depth_levels()[0]);
    assert_eq!(old_inputs, 2_244);
    let old_fitting = state.fitting.as_ref().expect("initial fitting bound");
    let old_key = old_fitting.reducer().write_key();
    let old_ticket = old_fitting.ticket(0);
    drop(bound);

    // The cached metadata changes before the reducer replaces its two texture handles.
    let selected = state.select_metadata(&context, &replacement, next).unwrap();
    assert_eq!(selected.size, next);
    assert_eq!(metadata_bytes(&selected), FALLBACK_METADATA_BYTES_19_BY_13);
    let selected_fitting = state.fitting.as_ref().expect("initial fitting retained");
    assert_eq!(selected_fitting.reducer().write_key(), old_key);
    old_ticket
        .validate()
        .expect("selection retains the old binding");
    let metadata_total = baseline.total() + u128::from(metadata_bytes(&selected));
    let rebound_total = metadata_total + 16;
    let before_rebind = census.snapshot();
    let rebound = state.bind(&context, selected).unwrap();
    let new_fitting = state.fitting.as_ref().expect("replacement fitting bound");
    assert_ne!(new_fitting.reducer().write_key(), old_key);
    assert!(matches!(
        old_ticket.validate(),
        Err(super::SdsmError::StaleResource)
    ));
    new_fitting
        .ticket(1)
        .validate()
        .expect("replacement is current");
    let after_rebind = census.snapshot();
    drop(state);
    let handle_only = census.snapshot();
    drop(rebound);
    let minimum = rebound_total + u128::from(old_inputs);
    assert!(
        before_rebind.total() >= minimum,
        "expected at least {minimum} bytes before rebind: {before_rebind}"
    );
    assert_eq!(after_rebind.total(), rebound_total);
    assert_eq!(handle_only.total(), metadata_total);
    assert_statistics_charge(&handle_only, &after_rebind);
    assert_eq!(census.snapshot(), baseline);
    assert_eq!(census.free(), Some(initial_free));
}

#[test]
fn no_prepass_fallback_is_counted_reused_resized_and_released() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let scheduler = hdr(&context, SIZE);
    let resized_scheduler = hdr(&context, [19, 13]);
    assert!(scheduler.ssao.is_none());
    assert!(resized_scheduler.ssao.is_none());
    let census = context.submission().census();
    let baseline = census.snapshot();
    let mut state = SceneDepthFitting::new(fitting_settings()).unwrap();

    let first = state.select_metadata(&context, &scheduler, SIZE).unwrap();
    assert_eq!(first.size, SIZE);
    let expected = metadata_bytes(&first);
    assert_eq!(expected, FALLBACK_METADATA_BYTES_17_BY_11);
    let first_snapshot = census.snapshot();
    assert_eq!(
        first_snapshot.total() - baseline.total(),
        u128::from(expected)
    );
    assert_same_handles(&first, state.metadata.as_ref().expect("fallback retained"));

    census.set_capacity(u64::MAX);
    let held = u64::MAX - census.free().expect("known census capacity");
    census.set_capacity(held);
    assert_eq!(census.free(), Some(0));

    let same = state.select_metadata(&context, &scheduler, SIZE).unwrap();
    assert_eq!(census.free(), Some(0));
    assert_same_handles(&first, &same);
    assert_eq!(census.snapshot(), first_snapshot);
    drop(same);
    drop(first);

    census.set_capacity(u64::MAX);
    let resized = state
        .select_metadata(&context, &resized_scheduler, [19, 13])
        .unwrap();
    assert_eq!(resized.size, [19, 13]);
    let resized_metadata_bytes = metadata_bytes(&resized);
    assert_eq!(resized_metadata_bytes, FALLBACK_METADATA_BYTES_19_BY_13);
    assert_ne!(resized_metadata_bytes, expected);
    let resized_snapshot = census.snapshot();
    assert_eq!(
        resized_snapshot.total() - baseline.total(),
        u128::from(resized_metadata_bytes)
    );
    drop(state);
    assert_eq!(census.snapshot(), resized_snapshot);
    drop(resized);
    assert_eq!(census.snapshot(), baseline);
}

fn assert_bound_fallback_switches_to_shared(
    context: &crate::device::GpuContext,
    scheduler: &FrameRenderer,
    fallback_scheduler: &FrameRenderer,
    shared: &crate::scene_metadata::SceneMetadata,
    settings: SdsmSettings,
) {
    let census = context.submission().census();
    let baseline = census.snapshot();
    assert!(fallback_scheduler.ssao.is_none());
    let mut transition = SceneDepthFitting::new(settings).unwrap();
    let fallback = transition
        .select_metadata(context, fallback_scheduler, SIZE)
        .unwrap();
    assert_eq!(fallback.size, SIZE);
    assert_same_handles(
        &fallback,
        transition.metadata.as_ref().expect("cached fallback"),
    );
    // Hold the original selection across the switch so that a release cannot hide a second charge.
    let retained_fallback = transition.bind(context, fallback).unwrap();
    let old_ticket = transition.fitting.as_ref().unwrap().ticket(0);
    let primed = census.snapshot();

    let selected_shared = transition
        .select_metadata(context, scheduler, SIZE)
        .unwrap();
    assert_same_handles(&selected_shared, shared);
    assert_ne!(selected_shared.depth, retained_fallback.depth);
    assert_eq!(census.snapshot(), primed);
    old_ticket.validate().unwrap();
    let shared_bound = transition.bind(context, selected_shared).unwrap();
    assert_same_handles(&shared_bound, shared);
    assert!(matches!(
        old_ticket.validate(),
        Err(super::SdsmError::StaleResource)
    ));
    assert_eq!(census.snapshot(), primed);
    drop(shared_bound);
    drop(transition);
    drop(retained_fallback);
    assert_eq!(census.snapshot(), baseline);
}

fn assert_statistics_charge(
    baseline: &worldrunner_render_gpu::census::CensusSnapshot,
    first_bind: &worldrunner_render_gpu::census::CensusSnapshot,
) {
    use worldrunner_render_gpu::census::{CensusSnapshot, ResourceClass};

    const BYTES: u64 = 16;
    let statistics = |snapshot: &CensusSnapshot| {
        snapshot
            .owners()
            .iter()
            .find(|(owner, _)| owner == "receiver depth statistics")
            .map_or(0, |(_, bytes)| *bytes)
    };
    let class = ResourceClass::Uniform;
    assert_eq!(first_bind.total(), baseline.total() + u128::from(BYTES));
    assert_eq!(first_bind.get(class), baseline.get(class) + BYTES);
    assert_eq!(statistics(first_bind), statistics(baseline) + BYTES);
}

fn assert_shared_binding_at_capacity(
    context: &crate::device::GpuContext,
    scheduler: &FrameRenderer,
    shared: &crate::scene_metadata::SceneMetadata,
    settings: SdsmSettings,
) {
    let mut state = SceneDepthFitting::new(settings).unwrap();
    let census = context.submission().census();
    let baseline = census.snapshot();
    // Include outstanding reservations, which are absent from the live resource snapshot.
    census.set_capacity(u64::MAX);
    let held = u64::MAX - census.free().expect("capacity is known");
    // Stating zero capacity means unknown. Hold the bind allowance even for an empty census.
    census.set_capacity(held + 16);
    let headroom = census
        .reserve(
            worldrunner_render_gpu::census::ResourceClass::Uniform,
            "pending reducer statistics",
            16,
        )
        .unwrap();
    assert_eq!(census.free(), Some(0));
    let selected = state.select_metadata(context, scheduler, SIZE).unwrap();
    assert_same_handles(&selected, shared);
    assert!(
        state.metadata.is_none(),
        "shared metadata is not fallback state"
    );
    assert_eq!(census.snapshot(), baseline);
    assert_eq!(census.free(), Some(0));

    drop(headroom);
    assert_eq!(census.free(), Some(16));
    let bound = state.bind(context, selected).unwrap();
    assert_same_handles(&bound, shared);
    let after_bind = census.snapshot();
    assert_statistics_charge(&baseline, &after_bind);
    assert_eq!(census.free(), Some(0));

    let ticket = state.fitting.as_ref().unwrap().ticket(0);
    let selected = state.select_metadata(context, scheduler, SIZE).unwrap();
    assert_same_handles(&selected, shared);
    assert_eq!(census.snapshot(), after_bind);
    assert_eq!(census.free(), Some(0));
    let again = state.bind(context, selected).unwrap();
    assert_same_handles(&again, shared);
    ticket.validate().expect("same inputs reuse the reducer");
    assert_eq!(census.snapshot(), after_bind);
    assert_eq!(census.free(), Some(0));
    drop(again);
    drop(bound);
    drop(state);
    assert_eq!(census.snapshot(), baseline);
    assert_eq!(census.free(), Some(16));
    census.set_capacity(u64::MAX);
}

#[test]
fn shared_scheduler_metadata_adds_no_fallback_census_charge() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let effects = depth_fitting_effects();
    assert!(effects.ssao().is_none() && effects.ssr().is_none());
    let scheduler = FrameRenderer::hdr(
        &context,
        SIZE,
        OffscreenTarget::COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        Some(&effects),
    )
    .unwrap();
    let shared = scheduler
        .ssao
        .as_ref()
        .expect("depth fitting admits a depth-only prepass");
    assert_eq!(shared.size, SIZE);
    assert!(!shared.passes.computes_occlusion());
    assert_ne!(&shared.passes.filtered, shared.passes.occlusion());
    let fallback_scheduler = hdr(&context, SIZE);
    let settings = SdsmSettings::from(effects.depth_fitting().expect("configured fitting"));
    assert_shared_binding_at_capacity(&context, &scheduler, shared, settings);
    assert_bound_fallback_switches_to_shared(
        &context,
        &scheduler,
        &fallback_scheduler,
        shared,
        settings,
    );
}

// Capture this immediately before the one-byte-short resize attempt, after the original
// metadata has been bound and the census budget has been set. Consume it immediately after
// refusal, before any later exact-fit attempt.
struct FailedResizeBinding {
    old_metadata: crate::scene_metadata::SceneMetadata,
    old_key: worldrunner_render_gpu::submission::capture::WriteKey,
    old_ticket: crate::shadows::sdsm::ReductionTicket,
    census_snapshot: worldrunner_render_gpu::census::CensusSnapshot,
    free_bytes: u64,
}

impl FailedResizeBinding {
    fn capture(
        context: &crate::device::GpuContext,
        state: &SceneDepthFitting,
        bound_metadata: crate::scene_metadata::SceneMetadata,
    ) -> Self {
        assert_eq!(bound_metadata.size, SIZE);
        let cached = state.metadata.as_ref().expect("fallback remains cached");
        assert_eq!(cached.size, SIZE);
        assert_same_handles(&bound_metadata, cached);
        assert_eq!(metadata_bytes(cached), FALLBACK_METADATA_BYTES_17_BY_11);

        let fitting = state.fitting.as_ref().expect("reducer remains installed");
        let old_key = fitting.reducer().write_key();
        let old_ticket = fitting.ticket(0);
        old_ticket
            .validate()
            .expect("capture starts with a current binding ticket");

        let census = context.submission().census();
        let free_bytes = census.free().expect("census capacity is known");
        assert_eq!(
            free_bytes,
            FALLBACK_METADATA_BYTES_19_BY_13 - 1,
            "resize budget is one byte below replacement metadata"
        );
        Self {
            old_metadata: bound_metadata,
            old_key,
            old_ticket,
            census_snapshot: census.snapshot(),
            free_bytes,
        }
    }

    fn assert_live_binding(&self, context: &crate::device::GpuContext, state: &SceneDepthFitting) {
        let fitting = state.fitting.as_ref().expect("reducer remains installed");
        assert_eq!(fitting.reducer().write_key(), self.old_key);
        self.old_ticket
            .validate()
            .expect("failed resize preserves the prior ticket generation");

        let cached = state.metadata.as_ref().expect("fallback remains cached");
        assert_eq!(cached.size, SIZE);
        assert_same_handles(&self.old_metadata, cached);
        assert_eq!(metadata_bytes(cached), FALLBACK_METADATA_BYTES_17_BY_11);

        let census = context.submission().census();
        assert_eq!(census.snapshot(), self.census_snapshot);
        assert_eq!(census.free(), Some(self.free_bytes));
    }

    fn assert_refusal_preserved_binding(
        self,
        context: &crate::device::GpuContext,
        state: &mut SceneDepthFitting,
        original_scheduler: &FrameRenderer,
    ) {
        self.assert_live_binding(context, state);

        let selected = state
            .select_metadata(context, original_scheduler, SIZE)
            .expect("original 17x11 scheduler still selects metadata");
        assert_same_handles(&self.old_metadata, &selected);
        let rebound = state
            .bind(context, selected)
            .expect("old metadata remains bindable after resize refusal");
        assert_same_handles(&self.old_metadata, &rebound);
        self.assert_live_binding(context, state);

        // Only the production owners should keep the original charge alive.
        drop(rebound);
        drop(self.old_metadata);
        let census = context.submission().census();
        assert_eq!(census.snapshot(), self.census_snapshot);
        assert_eq!(census.free(), Some(self.free_bytes));
    }
}

#[test]
fn resize_refusal_keeps_old_binding_and_fits_after_freeing_one_byte() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let next = [19, 13];
    let original = hdr(&context, SIZE);
    let replacement = hdr(&context, next);
    assert!(original.ssao.is_none() && replacement.ssao.is_none());
    let census = context.submission().census();
    let baseline = census.snapshot();
    let mut state = SceneDepthFitting::new(fitting_settings()).unwrap();
    let first = state.select_metadata(&context, &original, SIZE).unwrap();
    assert_eq!(first.size, SIZE);
    assert_eq!(metadata_bytes(&first), FALLBACK_METADATA_BYTES_17_BY_11);
    let bound = state.bind(&context, first).unwrap();

    census.set_capacity(u64::MAX);
    let held = u64::MAX - census.free().expect("known census capacity");
    census.set_capacity(held + FALLBACK_METADATA_BYTES_19_BY_13 - 1);
    let live = FailedResizeBinding::capture(&context, &state, bound);
    let refused = state.select_metadata(&context, &replacement, next);
    assert!(
        matches!(&refused, Err(crate::shadows::ShadowError::Memory(_))),
        "expected typed memory refusal on 6547-byte headroom, got {refused:?}"
    );
    live.assert_refusal_preserved_binding(&context, &mut state, &original);

    census.set_capacity(held + FALLBACK_METADATA_BYTES_19_BY_13);
    assert_eq!(census.free(), Some(FALLBACK_METADATA_BYTES_19_BY_13));
    let resized = state
        .select_metadata(&context, &replacement, next)
        .expect("6548-byte replacement fits after freeing one byte");
    assert_eq!(resized.size, next);
    assert_eq!(metadata_bytes(&resized), FALLBACK_METADATA_BYTES_19_BY_13);
    assert_same_handles(
        &resized,
        state.metadata.as_ref().expect("replacement cached"),
    );
    assert_eq!(census.free(), Some(0));
    census.set_capacity(u64::MAX);
    drop(state);
    drop(resized);
    assert_eq!(census.snapshot(), baseline);
}
