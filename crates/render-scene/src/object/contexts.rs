//! What each constructor of an object shader context knows when it builds the context, as
//! plain values. A constructor passes only its own inputs; [`enumeration`] derives every
//! constructor's value from one whole configuration, for the stock digest and admission.

use std::sync::Arc;

use worldrunner_render_plan::{SceneBlendKind, SceneSsaoReceiver};

use crate::compositor::terms::CaptureTerm;
use crate::object::program::Entry;
use crate::scene_metadata::MetadataOutput;
use crate::scene_metadata::receiver::{ReceiverCapture, ReceiverLayout};

#[cfg(test)]
mod contexts_tests;
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) mod enumeration;
#[cfg(test)]
mod enumeration_tests;

/// The root forward constructor and exactly what it knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForwardOrigin {
    /// `ScenePipelines::new` (`renderer.rs:156-199`): the caller's options.
    Plain { taa_velocity: bool, ssao: bool },
    /// `ssr::forward::install` (`ssr/forward.rs:183-206`): `velocity` after the colour-budget
    /// gate, and the scene's depth-relative application occlusion.
    Reflection {
        velocity: bool,
        application_ao: bool,
    },
    /// `shadows::resources::receiver_pipelines` (`shadows/resources.rs:377-413`): `velocity`
    /// after the colour-budget gate when the receivers draw reflections (:396-399).
    Shadowed {
        ssao: bool,
        reflection: bool,
        velocity: bool,
    },
}

/// The key of the receiver sibling a shadowed forward builds (`renderer/specular.rs:216-235`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReceiverSibling {
    pub layout: ReceiverLayout,
    pub card_reject: bool,
}

/// The receiver producer, as `ReceiverPayload::new` receives it (`receiver/targets.rs:28-34`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProducerInputs {
    pub output: MetadataOutput,
    pub layout: ReceiverLayout,
    /// The normal bias as `f32::to_bits`, so the value is `Eq`.
    pub bias_bits: u32,
    pub capture: ReceiverCapture,
}

/// A capture term replay, as `terms::pipelines_for` receives it (`compositor/terms.rs:193-198`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TermInputs {
    pub term: CaptureTerm,
    pub shadowed: bool,
    /// `None` without frame metadata; otherwise whether reflections are installed.
    pub screen: Option<bool>,
    /// The receiver the replay was gathered with, when `selected_pipelines` built its gather
    /// sibling (`draw.rs:639-652`).
    pub gather: Option<SceneSsaoReceiver>,
}

/// One forward-family context: its origin and the specialisations applied, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ForwardInputs {
    pub origin: ForwardOrigin,
    /// The receiver sibling `for_receiver_gradients` built; only on `Shadowed` origins.
    pub receiver: Option<ReceiverSibling>,
    /// The receiver `for_receiver` built a gather sibling for.
    pub gather: Option<SceneSsaoReceiver>,
    /// The local-light diagnostics variant.
    pub diagnostics: bool,
}

/// What one constructor knows when it builds one object context. Closed: a new constructor
/// that composes object text adds a variant, and every `match` on it stops compiling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ObjectContextInputs {
    Forward(ForwardInputs),
    /// `alpha_context` on the given selected forward.
    Alpha(ForwardInputs),
    /// `Context::blend(kind, depth_write)` on the alpha context of `alpha`.
    Blend {
        alpha: ForwardInputs,
        kind: SceneBlendKind,
        depth_write: bool,
    },
    /// `Context::contour` on the given selected forward.
    Contour(ForwardInputs),
    Prepass(MetadataOutput),
    Producer(ProducerInputs),
    Term(TermInputs),
    Caster,
}

impl ObjectContextInputs {
    /// The forward value a forward-only specialisation extends. The receiver-sibling,
    /// diagnostics, alpha, blend and contour steps apply only to forward contexts, so any other
    /// variant here is a constructor bug.
    pub(crate) fn forward(self, step: &'static str) -> ForwardInputs {
        match self {
            Self::Forward(forward) => forward,
            other => panic!("{step} of a non-forward context: {other:?}"),
        }
    }
}

/// The entry class of a context, without the caster's depth state, which no text or binding
/// depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntryClass {
    Forward,
    Blend(SceneBlendKind, bool),
    Contour,
    Caster,
}

impl EntryClass {
    /// The class of `entry`. Celestial contexts are not object contexts.
    pub(crate) fn of(entry: &Entry) -> Self {
        match entry {
            // A G-buffer context is its pass's forward context drawing game-declared programs.
            Entry::Forward | Entry::Gbuffer => Self::Forward,
            Entry::Blend(kind, depth_write) => Self::Blend(*kind, *depth_write),
            Entry::Contour => Self::Contour,
            Entry::Caster(_) => Self::Caster,
            Entry::Celestial => panic!("celestial contexts are not object contexts"),
        }
    }
}

/// The stored source of one object context, before decal composition, with the entry class
/// and the motion flag `Description` carries beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ObjectContextSource {
    pub entry: EntryClass,
    pub previous_transforms: bool,
    pub source: String,
}

/// Why a context cannot be built from its inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContextRefusal {
    ContourWithoutInvariantPosition,
    CasterKeepsInvariantPosition,
}

impl std::fmt::Display for ContextRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::ContourWithoutInvariantPosition => {
                "contour producers must keep invariant raster positions"
            }
            Self::CasterKeepsInvariantPosition => {
                "the caster keeps an invariant position after the independent rewrite"
            }
        })
    }
}

/// Where an object context text came from. Production builds carry only `Inputs`.
#[derive(Clone, Debug)]
pub(crate) enum TextOrigin {
    /// Recorded constructor inputs, the only origin in non-test builds.
    Inputs(ObjectContextInputs),
    /// Free text from a test-only entry; holds the undiagnosed text, like
    /// `Specialization::source`.
    #[cfg(test)]
    Verbatim(Arc<str>),
}

/// A stored object context text, where it came from, its motion flag and its entry class.
/// In non-test builds the only constructor is [`Self::of`] (through [`Self::built`]), so
/// `source == object_context_source(inputs)?.source` holds by type.
#[derive(Clone, Debug)]
pub(crate) struct StoredText {
    origin: TextOrigin,
    source: Arc<str>,
    previous_transforms: bool,
    /// The entry class `object_context_source` returned; `None` for `Verbatim`.
    entry: Option<EntryClass>,
}

impl StoredText {
    /// Builds a stored text from `inputs` through [`object_context_source`].
    pub(crate) fn of(inputs: ObjectContextInputs) -> Result<Self, ContextRefusal> {
        let built = object_context_source(inputs)?;
        Ok(Self {
            origin: TextOrigin::Inputs(inputs),
            source: built.source.into(),
            previous_transforms: built.previous_transforms,
            entry: Some(built.entry),
        })
    }

    /// [`Self::of`], turning a refusal into a panic through [`built_or_panic`].
    pub(crate) fn built(inputs: ObjectContextInputs) -> Self {
        built_or_panic(Self::of(inputs))
    }

    /// The recorded inputs. Panics on `Verbatim` test texts.
    #[cfg(test)]
    pub(crate) fn inputs(&self) -> ObjectContextInputs {
        match self.origin {
            TextOrigin::Inputs(inputs) => inputs,
            TextOrigin::Verbatim(_) => panic!("test text has no recorded inputs"),
        }
    }

    /// The origin read by `Context::blend` and `Context::contour` to choose their column.
    pub(crate) fn origin(&self) -> &TextOrigin {
        &self.origin
    }

    /// The entry class `Context::new` checks against `description.entry`.
    pub(crate) fn entry(&self) -> Option<EntryClass> {
        self.entry
    }

    /// A stored text from free text `undiagnosed`, instrumented when `diagnostics` is true.
    /// `previous_transforms` is read from the undiagnosed text.
    #[cfg(test)]
    pub(crate) fn verbatim(undiagnosed: &str, diagnostics: bool) -> Self {
        let source: Arc<str> = if diagnostics {
            step::diagnostics(undiagnosed).into()
        } else {
            undiagnosed.into()
        };
        Self {
            origin: TextOrigin::Verbatim(undiagnosed.into()),
            source,
            previous_transforms: undiagnosed.contains(crate::velocity::MARKER),
            entry: None,
        }
    }

    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn previous_transforms(&self) -> bool {
        self.previous_transforms
    }
}

/// The one place a [`ContextRefusal`] becomes a panic, keeping the exact message string.
pub(crate) fn built_or_panic<T>(result: Result<T, ContextRefusal>) -> T {
    result.unwrap_or_else(|refusal| panic!("{refusal}"))
}

/// The stored source of the context `inputs` describes: the one function every object context
/// text comes from.
pub(crate) fn object_context_source(
    inputs: ObjectContextInputs,
) -> Result<ObjectContextSource, ContextRefusal> {
    let built = match inputs {
        ObjectContextInputs::Forward(forward) => forward_context(forward_source(forward)),
        ObjectContextInputs::Alpha(forward) => alpha_context(forward, EntryClass::Forward),
        ObjectContextInputs::Blend {
            alpha,
            kind,
            depth_write,
        } => alpha_context(alpha, EntryClass::Blend(kind, depth_write)),
        ObjectContextInputs::Contour(forward) => {
            assert!(
                !forward.diagnostics,
                "contours draw the uninstrumented forward: {forward:?}"
            );
            let parent = forward_source(forward);
            ObjectContextSource {
                entry: EntryClass::Contour,
                previous_transforms: parent.contains(crate::velocity::MARKER),
                source: step::contour(&parent)?,
            }
        }
        ObjectContextInputs::Prepass(output) => {
            forward_context(crate::scene_metadata::sources(output).object)
        }
        ObjectContextInputs::Producer(producer) => forward_context(
            crate::scene_metadata::receiver::producer_sources(
                producer.output,
                producer.layout,
                f32::from_bits(producer.bias_bits),
                producer.capture,
            )
            .object,
        ),
        ObjectContextInputs::Term(term) => forward_context(term_source(term)),
        ObjectContextInputs::Caster => caster_context()?,
    };
    assert!(
        !built.source.contains(crate::draw::decals::SHAPES_MARKER),
        "object context text must not carry decal shape bindings before composition: {inputs:?}"
    );
    Ok(built)
}

/// A context built through `ScenePipelines::with_constants`, which takes the motion flag from
/// the velocity marker (`renderer.rs:303`).
fn forward_context(source: String) -> ObjectContextSource {
    ObjectContextSource {
        entry: EntryClass::Forward,
        previous_transforms: source.contains(crate::velocity::MARKER),
        source,
    }
}

/// The origin's text, then the receiver sibling, the gather sibling and the diagnostics
/// variant, in the order production specialises.
fn forward_source(forward: ForwardInputs) -> String {
    let mut text = origin_source(forward.origin);
    if let Some(sibling) = forward.receiver {
        assert!(
            matches!(forward.origin, ForwardOrigin::Shadowed { .. }),
            "only shadowed forwards build receiver siblings: {forward:?}"
        );
        text = step::receiver(&text, sibling);
    }
    if let Some(receiver) = forward.gather {
        text = step::gather(&text, receiver)
            .unwrap_or_else(|| panic!("no gather sibling exists for {forward:?}"));
    }
    if forward.diagnostics {
        text = step::diagnostics(&text);
    }
    text
}

fn origin_source(origin: ForwardOrigin) -> String {
    match origin {
        ForwardOrigin::Plain { taa_velocity, ssao } => {
            let object = if taa_velocity {
                crate::velocity::object_source(crate::shader::ENVIRONMENT_WGSL)
            } else {
                crate::shader::ENVIRONMENT_WGSL.to_owned()
            };
            if ssao {
                crate::ssao::ambient_source(&object)
            } else {
                object
            }
        }
        ForwardOrigin::Reflection {
            velocity,
            application_ao,
        } => {
            crate::ssr::forward::velocity_sources(
                crate::shader::ForwardSources::STOCK,
                velocity,
                application_ao,
            )
            .object
        }
        ForwardOrigin::Shadowed {
            ssao,
            reflection,
            velocity,
        } => crate::shadows::receiver_sources(ssao, reflection, velocity).object,
    }
}

/// The alpha context of the selected `forward`: built from the pass's stock text, so it reads
/// only whether the forward is shadowed, whether it draws reflections and whether it is
/// instrumented. It never writes object motion (`renderer/specular.rs:194`).
fn alpha_context(forward: ForwardInputs, entry: EntryClass) -> ObjectContextSource {
    let undiagnosed = forward_source(ForwardInputs {
        diagnostics: false,
        ..forward
    });
    let shadowed = matches!(forward.origin, ForwardOrigin::Shadowed { .. });
    ObjectContextSource {
        entry,
        previous_transforms: false,
        source: step::alpha(&undiagnosed, shadowed, forward.diagnostics),
    }
}

/// The capture term replay text `terms::pipelines_for` builds (`compositor/terms.rs:181-220`),
/// then its gather sibling.
fn term_source(term: TermInputs) -> String {
    let stock = crate::shadows::capture_sources(term.shadowed);
    let split = crate::compositor::terms::term_sources(stock, term.term);
    let text =
        crate::compositor::terms::sources(split, term.screen.is_some(), term.screen == Some(true))
            .object;
    match term.gather {
        None => text,
        Some(receiver) => step::gather(&text, receiver)
            .unwrap_or_else(|| panic!("no gather sibling exists for {term:?}")),
    }
}

/// The shadow caster: `depth_source()`, whose independent-depth rewrite must leave no
/// invariant position (`renderer/depth.rs:27-39`).
fn caster_context() -> Result<ObjectContextSource, ContextRefusal> {
    let source = crate::shadows::depth_source();
    if crate::renderer::depth::DepthMode::Independent
        .vertex_source(&source)
        .contains("@invariant")
    {
        return Err(ContextRefusal::CasterKeepsInvariantPosition);
    }
    Ok(ObjectContextSource {
        entry: EntryClass::Caster,
        previous_transforms: false,
        source,
    })
}

/// The text change of each specialisation, as a pure function of the parent text.
pub(crate) mod step {
    use worldrunner_render_plan::SceneSsaoReceiver;

    use super::{ContextRefusal, ReceiverSibling};

    /// The relief-card receiver sibling (`renderer/specular.rs:227-231`): the card reject when
    /// selected, the paired consumer otherwise.
    pub(crate) fn receiver(text: &str, sibling: ReceiverSibling) -> String {
        use crate::scene_metadata::receiver as metadata;
        if sibling.card_reject {
            metadata::card_reject_source(text, sibling.layout)
        } else {
            metadata::consumer_source(text, sibling.layout, false)
        }
    }

    /// The gather sibling `for_receiver` builds (`renderer/specular.rs:314-354`), or `None`
    /// when it returns the parent: a non-gathering receiver, a text that does not read screen
    /// occlusion, or one already gathered.
    pub(crate) fn gather(text: &str, receiver: SceneSsaoReceiver) -> Option<String> {
        match receiver {
            SceneSsaoReceiver::Nearest => None,
            SceneSsaoReceiver::DepthAwareGather => (text.contains("fn screen_ao(")
                && !text.contains("fn receiver_gather("))
            .then(|| crate::ssao::receiver::source(text, receiver)),
        }
    }

    /// The local-light diagnostics variant (`renderer.rs:257-266`).
    pub(crate) fn diagnostics(text: &str) -> String {
        crate::renderer::local_light_diagnostics::source(text)
    }

    /// The alpha text (`renderer/specular.rs:165-185`): the stock text of the pass, the
    /// diagnostics rewrite when instrumented, then the reflection replay when the undiagnosed
    /// selected text draws reflections.
    pub(crate) fn alpha(undiagnosed: &str, shadowed: bool, diagnostics: bool) -> String {
        let stock = if shadowed {
            crate::shadows::SHADOWED_WGSL
        } else {
            crate::shader::ENVIRONMENT_WGSL
        };
        let stock = if diagnostics {
            self::diagnostics(stock)
        } else {
            stock.to_owned()
        };
        if undiagnosed.contains("fn forward_reflection(") {
            crate::ssr::forward::replay_source(&stock, false)
        } else {
            stock
        }
    }

    /// The contour text (`object/contour.rs:42-62`): the parent, a newline and the contour
    /// shader. Its parent must keep an invariant raster position.
    pub(crate) fn contour(text: &str) -> Result<String, ContextRefusal> {
        if !text.contains("@invariant @builtin(position)") {
            return Err(ContextRefusal::ContourWithoutInvariantPosition);
        }
        Ok(format!(
            "{}\n{}",
            text,
            include_str!("../shader/contour.wgsl")
        ))
    }
}
