//! The stock plan of a frame: the contributors collected in order, then ordered once.
use super::LogicalSchedule;
use super::cache::{Key, Lookup, PlanCache, Probe};
use super::shape::{self, Identity, Shape};
use crate::compositor::order_memo::OrderMemo;
use crate::compositor::{
    forward_order,
    game::reconcile_loads,
    overlay::OverlayStage,
    pass_plan::{OpaqueRouting, PassPlanMut},
    snapshots::{self, FrameFeatures, SnapshotState},
};
use crate::frame::FrameUniform;
use crate::scene_metadata::SceneMetadata;
use crate::ssao::passes::ScreenFeature;
use crate::ssr::{ReflectionFeature, Ssr};
use crate::water::{
    Water,
    planning::{SnapshotFrame, SnapshotPlan},
    snapshots::{SnapshotFeature, Snapshots},
};
use std::sync::Arc;
use worldrunner_render_plan::{SceneSsao, SceneSsr};
use worldrunner_render_post::{
    AttachmentView, BorrowedFeature, FeatureDeclaration, FrameConfig, FrameError, PassDeclaration,
    PassSlot, PostChain, ToneMapOutput,
};

/// What the caller authored: the base passes with the views they name, and the declarations of
/// the features that draw in them.
pub(crate) struct Authored<'a> {
    pub opaque: OpaqueRouting<'a>,
    pub views: &'a [AttachmentView],
    pub features: &'a [FeatureDeclaration],
}

/// A planned frame: its logical schedule and the views its attachments select.
#[derive(Clone, Copy)]
struct Planned<'a> {
    schedule: &'a LogicalSchedule,
    views: &'a [AttachmentView],
}

/// The allocations a binding table is resolved against.
#[derive(Clone, Copy)]
struct Allocations<'a> {
    owned: &'a shape::Owned<'a>,
    /// The frame slot's snapshot bank, once the renderer has allocated it.
    snapshots: Option<&'a [Snapshots; 3]>,
}

/// The renderer state a stock plan reads. It decides the schedule through the settings and
/// the extents and formats of what is allocated, and decides the binding table through the
/// allocations themselves.
pub(crate) struct Environment<'s> {
    pub config: FrameConfig,
    pub frame: FrameUniform,
    pub slot: usize,
    pub ssao: Option<&'s SceneMetadata>,
    pub ssr: Option<&'s Ssr>,
    /// The water the stock passes draw. It is `None` while a game feature draws the water.
    pub water: Option<&'s Water>,
    pub velocity: Option<wgpu::Texture>,
    /// The screen-space settings the renderer was configured with.
    pub ssao_requested: Option<SceneSsao>,
    pub ssr_requested: Option<SceneSsr>,
    /// The deferred route described by the scene's authored pass list.
    pub deferred: shape::DeferredShape,
    /// Whether depth-tested overlay geometry reads the post-water depth.
    pub overlay_depth: bool,
    /// Whether a shadow binding accompanies the frame.
    pub shadow: bool,
}

impl<'s> Environment<'s> {
    fn reflection(
        &self,
        views: &[AttachmentView],
        opaque: &OpaqueRouting<'_>,
    ) -> Result<Option<ReflectionFeature<'s>>, FrameError> {
        let water = self
            .water
            .map(|water| crate::ssr::water::Inputs::new(water, self.slot));
        self.ssr
            .map(|ssr| ssr.feature(&self.frame, views, self.config, water, opaque.select()?))
            .transpose()
    }
}

/// The state a plan updates: the retained features it plans, the snapshot banks it allocates and
/// the overlay's depth binding.
pub(crate) struct Parts<'a> {
    pub cache: &'a parking_lot::RwLock<PlanCache>,
    pub chain: &'a mut PostChain<ToneMapOutput>,
    pub snapshots: &'a mut Option<[Snapshots; 3]>,
    pub overlay: &'a mut OverlayStage,
    pub expected: Option<&'a crate::compositor::snapshot_capture::ExpectedWrites>,
}

/// The per-frame executors of the stock effects. Each holds this frame's uniforms and bind
/// groups, so none of them is part of the cached schedule.
struct Executors<'s> {
    screen: Option<ScreenFeature<'s>>,
    reflection: Option<ReflectionFeature<'s>>,
    snapshot: Option<SnapshotFeature>,
}

/// A frame's plan: its schedule and binding table, and the executors of its stock effects.
pub(crate) struct StockFrame<'s> {
    pub schedule: Arc<LogicalSchedule>,
    pub views: Arc<Vec<AttachmentView>>,
    executors: Executors<'s>,
}

impl StockFrame<'_> {
    /// The features of the frame in the order their declarations were planned: the caller's, the
    /// screen-space passes, reflections and snapshots. Retained features are the chain's.
    pub(crate) fn features<'a>(
        &'a mut self,
        caller: &'a mut [BorrowedFeature<'_>],
    ) -> Vec<BorrowedFeature<'a>> {
        let schedule = &*self.schedule;
        let mut features: Vec<_> = caller
            .iter_mut()
            .zip(&schedule.features)
            .map(|(feature, declaration)| BorrowedFeature {
                declaration: declaration.clone(),
                prepared: &mut *feature.prepared,
            })
            .collect();
        let Executors {
            screen,
            reflection,
            snapshot,
        } = &mut self.executors;
        if let (Some(prepared), Some(declaration)) = (screen, &schedule.screen) {
            features.push(BorrowedFeature {
                declaration: declaration.clone(),
                prepared,
            });
        }
        if let (Some(prepared), Some(declaration)) = (reflection, &schedule.reflection) {
            features.push(BorrowedFeature {
                declaration: declaration.clone(),
                prepared,
            });
        }
        if let (Some(prepared), Some(declaration)) = (snapshot, &schedule.snapshot) {
            features.push(BorrowedFeature {
                declaration: declaration.clone(),
                prepared,
            });
        }
        features
    }
}

struct Derived<'s> {
    schedule: LogicalSchedule,
    views: Vec<AttachmentView>,
    executors: Executors<'s>,
}

/// The cache decision and identity used to make or reuse a plan.
struct PlanDecision {
    probe: Probe,
    lookup: Lookup<LogicalSchedule>,
    cacheable: bool,
}

/// Plans a frame: reuses its schedule and binding table when the cache has them for this key and
/// these allocations, and builds what it lacks.
///
/// # Errors
/// The errors of the contributors, in the order they plan.
pub(crate) fn plan_frame<'s>(
    device: &wgpu::Device,
    mut parts: Parts<'_>,
    environment: &Environment<'s>,
    authored: &Authored<'_>,
) -> Result<StockFrame<'s>, FrameError> {
    let probe = probe(environment, authored, parts.snapshots.as_ref());
    let cacheable =
        parts.chain.registered_feature_count() == usize::from(environment.water.is_some());
    let lookup = if cacheable {
        parts.cache.write().frames.lookup(&probe)
    } else {
        Lookup::Absent
    };
    let lookup = match lookup {
        Lookup::Bound { schedule, .. }
            if !schedule_matches_deferred(&schedule, &environment.deferred) =>
        {
            Lookup::Absent
        }
        other => other,
    };

    plan_decision(
        device,
        &mut parts,
        environment,
        authored,
        PlanDecision {
            probe,
            lookup,
            cacheable,
        },
    )
}

fn plan_decision<'s>(
    device: &wgpu::Device,
    parts: &mut Parts<'_>,
    environment: &Environment<'s>,
    authored: &Authored<'_>,
    decision: PlanDecision,
) -> Result<StockFrame<'s>, FrameError> {
    let PlanDecision {
        probe,
        lookup,
        cacheable,
    } = decision;
    let frame = match lookup {
        Lookup::Bound {
            schedule,
            views,
            binding,
        } => reuse_bound(
            device,
            parts,
            environment,
            authored,
            BoundLookup {
                schedule,
                views,
                binding,
            },
        )?,
        Lookup::Unbound | Lookup::Absent => {
            build_plan(device, parts, environment, authored, probe, cacheable)?
        }
    };
    parts.overlay.prepare_depth(
        device,
        parts
            .snapshots
            .as_ref()
            .map(|slots| &slots[environment.slot]),
        &environment.frame,
    );
    Ok(frame)
}

struct BoundLookup {
    schedule: Arc<LogicalSchedule>,
    views: Arc<Vec<AttachmentView>>,
    binding: u64,
}

fn reuse_bound<'s>(
    device: &wgpu::Device,
    parts: &mut Parts<'_>,
    environment: &Environment<'s>,
    authored: &Authored<'_>,
    bound: BoundLookup,
) -> Result<StockFrame<'s>, FrameError> {
    let BoundLookup {
        schedule,
        views,
        binding,
    } = bound;
    if let Some(expected) = parts.expected {
        expected.check(environment.slot, schedule.request, &schedule.retained)?;
    }
    #[cfg(any(test, debug_assertions))]
    verify(
        device,
        parts.chain,
        parts.snapshots,
        environment,
        authored,
        Planned {
            schedule: &schedule,
            views: &views,
        },
    );
    parts.chain.adopt_planned_features(&schedule.retained);
    let executors = executors(
        device,
        parts.snapshots,
        environment,
        Planned {
            schedule: &schedule,
            views: &views,
        },
        &authored.opaque,
    )?;
    parts.cache.write().counters.reused(binding);
    Ok(StockFrame {
        schedule,
        views,
        executors,
    })
}

fn build_plan<'s>(
    device: &wgpu::Device,
    parts: &mut Parts<'_>,
    environment: &Environment<'s>,
    authored: &Authored<'_>,
    probe: Probe,
    cacheable: bool,
) -> Result<StockFrame<'s>, FrameError> {
    // Game features plan inside `derive`, so the cache is not locked while it runs.
    let mut orders = std::mem::take(&mut parts.cache.write().orders);
    let derived = derive(
        device,
        Planners {
            chain: parts.chain,
            snapshots: parts.snapshots,
            orders: &mut orders,
        },
        environment,
        authored,
        parts.expected,
    );
    let mut cache = parts.cache.write();
    // A refused plan keeps the orders too.
    cache.orders = orders;
    let Derived {
        schedule,
        views,
        executors,
    } = derived?;
    let (schedule, views) = if cacheable {
        // Deriving may allocate the snapshot banks. Resolve the table against those allocations
        // so the next frame probes the same bank that this plan was stored for.
        let probe = Probe {
            identity: identity(
                environment,
                authored,
                Allocations {
                    owned: &shape::owned(environment),
                    snapshots: parts.snapshots.as_ref(),
                },
            ),
            key: probe.key,
        };
        let PlanCache {
            frames, counters, ..
        } = &mut *cache;
        frames.store(counters, probe, schedule, views)
    } else {
        cache.counters.uncached();
        (Arc::new(schedule), Arc::new(views))
    };
    Ok(StockFrame {
        schedule,
        views,
        executors,
    })
}

pub(super) fn probe(
    environment: &Environment<'_>,
    authored: &Authored<'_>,
    snapshots: Option<&[Snapshots; 3]>,
) -> Probe {
    let owned = shape::owned(environment);
    Probe {
        key: Key {
            shape: Shape::new(environment, &owned),
            passes: authored.opaque.passes.to_vec(),
            mesh_alpha: authored.opaque.mesh_alpha,
            features: authored.features.to_vec(),
            views: authored
                .views
                .iter()
                .map(AttachmentView::resource)
                .collect(),
            shadow: environment.shadow,
        },
        identity: identity(
            environment,
            authored,
            Allocations {
                owned: &owned,
                snapshots,
            },
        ),
    }
}

/// The identity of the allocations a binding table is resolved against, which include the frame
/// slot's snapshot bank once the renderer has allocated it.
fn identity(
    environment: &Environment<'_>,
    authored: &Authored<'_>,
    allocations: Allocations<'_>,
) -> Identity {
    let Allocations { owned, snapshots } = allocations;
    let bank = shape::snapshot_bank(environment, snapshots);
    Identity::new(environment, authored, owned, &bank)
}

struct Contributors<'s> {
    passes: Vec<PassDeclaration>,
    views: Vec<AttachmentView>,
    screen: Option<ScreenFeature<'s>>,
    screen_declaration: Option<FeatureDeclaration>,
    reflection: Option<ReflectionFeature<'s>>,
    reflection_declaration: Option<FeatureDeclaration>,
    pre_alpha: bool,
    retained: Vec<FeatureDeclaration>,
}

/// The renderer's state that deriving a plan uses.
struct Planners<'a> {
    chain: &'a mut PostChain<ToneMapOutput>,
    snapshots: &'a mut Option<[Snapshots; 3]>,
    orders: &'a mut OrderMemo,
}

/// Plans the frame from the caller's passes in the order the contributors add theirs, then
/// orders it. This is where the stock plan is decided; the cache only remembers its result.
fn derive<'s>(
    device: &wgpu::Device,
    planners: Planners<'_>,
    environment: &Environment<'s>,
    authored: &Authored<'_>,
    expected: Option<&crate::compositor::snapshot_capture::ExpectedWrites>,
) -> Result<Derived<'s>, FrameError> {
    let Planners {
        chain,
        snapshots,
        orders,
    } = planners;
    let mut contributors = schedule_contributors(chain, environment, authored, expected)?;
    let SnapshotPlan { request, drawing } = snapshot_plan(
        device,
        snapshots,
        environment,
        authored,
        &mut contributors,
        expected,
    )?;
    finish_derived(
        environment,
        authored,
        contributors,
        request,
        drawing,
        orders,
    )
}

fn schedule_contributors<'s>(
    chain: &mut PostChain<ToneMapOutput>,
    environment: &Environment<'s>,
    authored: &Authored<'_>,
    expected: Option<&crate::compositor::snapshot_capture::ExpectedWrites>,
) -> Result<Contributors<'s>, FrameError> {
    let mut passes = authored.opaque.passes.to_vec();
    let mut views = authored.views.to_vec();
    let screen = ScreenFeature::installed(environment.ssao, environment.ssr, &environment.frame);
    let screen_declaration = screen
        .as_ref()
        .map(|screen| screen.schedule(&authored.opaque, PassPlanMut::new(&mut passes, &mut views)))
        .transpose()?;
    let reflection = environment.reflection(&views, &authored.opaque)?;
    let pre_alpha = reflection
        .as_ref()
        .is_some_and(ReflectionFeature::before_alpha);
    let reflection_declaration = reflection
        .as_ref()
        .map(|reflection| {
            reflection.schedule(
                &mut passes,
                &mut views,
                authored.opaque.select()?.pass.entry(),
            )
        })
        .transpose()?;
    let retained = chain.plan_features(&mut passes, &mut views)?;
    if let Some(expected) = expected {
        expected.check_retained(environment.slot, &retained)?;
    }
    Ok(Contributors {
        passes,
        views,
        screen,
        screen_declaration,
        reflection,
        reflection_declaration,
        pre_alpha,
        retained,
    })
}

fn snapshot_plan(
    device: &wgpu::Device,
    snapshots: &mut Option<[Snapshots; 3]>,
    environment: &Environment<'_>,
    authored: &Authored<'_>,
    contributors: &mut Contributors<'_>,
    expected: Option<&crate::compositor::snapshot_capture::ExpectedWrites>,
) -> Result<SnapshotPlan, FrameError> {
    let declared: Vec<&FeatureDeclaration> = authored
        .features
        .iter()
        .chain(&contributors.screen_declaration)
        .chain(&contributors.reflection_declaration)
        .collect();
    snapshots::plan(
        device,
        SnapshotState {
            banks: snapshots,
            overlay_depth: environment.overlay_depth,
            before_alpha: contributors.pre_alpha,
            stock_reflections: environment.ssr.is_some(),
            opaque: &authored.opaque,
        },
        SnapshotFrame {
            config: environment.config,
            uniform: &environment.frame,
            slot: environment.slot,
        },
        environment.water.is_some(),
        PassPlanMut::new(&mut contributors.passes, &mut contributors.views),
        FrameFeatures {
            own: &declared,
            retained: &contributors.retained,
            expected,
        },
    )
}

fn finish_derived<'s>(
    environment: &Environment<'s>,
    authored: &Authored<'_>,
    mut contributors: Contributors<'s>,
    request: crate::water::planning::SnapshotRequest,
    drawing: Option<crate::water::planning::SnapshotDrawing>,
    orders: &mut OrderMemo,
) -> Result<Derived<'s>, FrameError> {
    let (mut snapshot_declaration, snapshot) = drawing
        .map(|drawing| (drawing.declaration, drawing.feature))
        .unzip();
    schedule_screen_reads(
        environment.ssao,
        contributors.screen_declaration.as_mut(),
        authored.features,
        [
            contributors.reflection_declaration.as_ref(),
            snapshot_declaration.as_ref(),
        ],
        &contributors.retained,
        PassPlanMut::new(&mut contributors.passes, &mut contributors.views),
    )?;
    let mut features = authored.features.to_vec();
    apply_planned_colour_layouts(
        &mut features,
        [
            contributors.screen_declaration.as_mut(),
            contributors.reflection_declaration.as_mut(),
            snapshot_declaration.as_mut(),
        ],
        &contributors.passes,
    );
    let mut declarations: Vec<&FeatureDeclaration> = authored.features.iter().collect();
    declarations.extend(contributors.screen_declaration.iter());
    declarations.extend(contributors.reflection_declaration.iter());
    declarations.extend(snapshot_declaration.iter());
    declarations.extend(&contributors.retained);
    forward_order::forward_order_remembered(
        &mut contributors.passes,
        &declarations,
        &contributors.views,
        contributors
            .reflection_declaration
            .as_ref()
            .filter(|_| contributors.pre_alpha),
        orders,
    )?;
    reconcile_loads(&mut contributors.passes);
    Ok(derived_from_contributors(
        contributors,
        features,
        snapshot_declaration,
        snapshot,
        request,
    ))
}

fn derived_from_contributors(
    contributors: Contributors<'_>,
    features: Vec<FeatureDeclaration>,
    snapshot_declaration: Option<FeatureDeclaration>,
    snapshot: Option<SnapshotFeature>,
    request: crate::water::planning::SnapshotRequest,
) -> Derived<'_> {
    let Contributors {
        passes,
        views,
        screen,
        screen_declaration,
        reflection,
        reflection_declaration,
        retained,
        ..
    } = contributors;
    Derived {
        schedule: LogicalSchedule {
            passes,
            features,
            screen: screen_declaration,
            reflection: reflection_declaration,
            snapshot: snapshot_declaration,
            retained,
            request,
        },
        views,
        executors: Executors {
            screen,
            reflection,
            snapshot,
        },
    }
}

/// Adds to the screen feature the stages that the caller's, reflection, snapshot and retained
/// declarations read, once every other feature of the frame has planned.
fn schedule_screen_reads(
    ssao: Option<&SceneMetadata>,
    screen: Option<&mut FeatureDeclaration>,
    authored: &[FeatureDeclaration],
    planned: [Option<&FeatureDeclaration>; 2],
    retained: &[FeatureDeclaration],
    plan: PassPlanMut<'_>,
) -> Result<(), FrameError> {
    let (Some(ssao), Some(screen)) = (ssao, screen) else {
        return Ok(());
    };
    let others = authored
        .iter()
        .chain(planned.into_iter().flatten())
        .chain(retained);
    crate::ssao::passes::schedule_declared_reads(ssao, plan, screen, others)
}

fn apply_planned_colour_layouts(
    features: &mut [FeatureDeclaration],
    effects: [Option<&mut FeatureDeclaration>; 3],
    passes: &[PassDeclaration],
) {
    // An Opaque entry may repeat with its own colour layout, so each feature pass takes the
    // formats of the planned pass for its own entry. A pass with no planned entry is left
    // for frame validation to report.
    for declaration in features.iter_mut().chain(effects.into_iter().flatten()) {
        take_planned_colour_layout(declaration, passes);
    }
}

fn take_planned_colour_layout(declaration: &mut FeatureDeclaration, passes: &[PassDeclaration]) {
    for pass in &mut declaration.passes {
        if pass.slot != PassSlot::Opaque {
            continue;
        }
        if let Some(planned) = passes
            .iter()
            .find(|planned| planned.entry() == pass.entry())
        {
            pass.additional_color_formats = planned
                .additional_colors
                .iter()
                .map(|attachment| attachment.format)
                .collect();
        }
    }
}

/// The executors of a planned frame, from its schedule and binding table.
fn executors<'s>(
    device: &wgpu::Device,
    snapshots: &mut Option<[Snapshots; 3]>,
    environment: &Environment<'s>,
    planned: Planned<'_>,
    opaque: &OpaqueRouting<'_>,
) -> Result<Executors<'s>, FrameError> {
    let Planned { schedule, views } = planned;
    Ok(Executors {
        screen: ScreenFeature::installed(environment.ssao, environment.ssr, &environment.frame),
        reflection: environment.reflection(views, opaque)?,
        snapshot: crate::water::planning::snapshot_executor(
            device,
            snapshots,
            SnapshotFrame {
                config: environment.config,
                uniform: &environment.frame,
                slot: environment.slot,
            },
            views,
            opaque,
            schedule.request,
        )?,
    })
}

fn schedule_matches_deferred(schedule: &LogicalSchedule, deferred: &shape::DeferredShape) -> bool {
    shape::DeferredShape::for_frame(&schedule.passes, None) == *deferred
}

/// A cached plan must be the plan a fresh build gives. The key and the identity are meant to
/// cover everything that decides them, and this is how a test or a debug build finds what they
/// miss. A release build reuses a hit without rebuilding it.
#[cfg(any(test, debug_assertions))]
fn verify(
    device: &wgpu::Device,
    chain: &mut PostChain<ToneMapOutput>,
    snapshots: &mut Option<[Snapshots; 3]>,
    environment: &Environment<'_>,
    authored: &Authored<'_>,
    cached: Planned<'_>,
) {
    let planners = Planners {
        chain,
        snapshots,
        orders: &mut OrderMemo::default(),
    };
    let fresh = derive(device, planners, environment, authored, None)
        .unwrap_or_else(|error| panic!("a cached plan stands where a fresh build fails: {error}"));
    assert_eq!(
        fresh.schedule, *cached.schedule,
        "the cached logical schedule differs from a fresh build"
    );
    assert_eq!(
        shape::identities(&fresh.views),
        shape::identities(cached.views),
        "the cached binding table differs from a fresh build"
    );
}
