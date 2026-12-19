//! Section 6 of the stock digest: the composed source of every object context over the
//! configuration set, the map from each configuration to its contexts and source indices,
//! and the counts. It lives beside `stock_digest_tests`, which calls it from `artefacts`.

use std::{collections::BTreeMap, fmt::Write};

// 6. Context sources: the composed WGSL text of every object context.
use crate::object::compose::{ContextText, compose_object_source};
use crate::object::contexts::EntryClass;
use crate::object::contexts::enumeration::{
    ObjectContextConfig, ObjectFrameInputs, ObjectSceneInputs, object_context_sources,
};
use crate::object::layout::GeometryLayout;
use crate::stock_digest_contexts::{
    Construction, DeviceRow, Frame, buildable, configuration_set, object_inputs, text_inputs,
    two_decal_shapes,
};

/// The memo key of a group of configurations: their text inputs and the decal step's class.
type GroupKey = (
    (
        Construction,
        bool,
        bool,
        u8,
        crate::scene_metadata::receiver::ReceiverLayout,
        bool,
    ),
    bool,
);

/// One context of a group: its name and the indices of its composed static and skinned
/// sources, the skinned one absent where the context refuses skinned geometry.
struct ComposedContext {
    name: &'static str,
    entry: &'static str,
    static_source: usize,
    skinned_source: Option<usize>,
}

/// Distinct composed sources in order of first appearance. Each stored text is composed once
/// per decal class and geometry; equal composed texts share one artefact.
#[derive(Default)]
struct DistinctSources {
    by_text: std::collections::HashMap<String, usize>,
    by_input: std::collections::HashMap<(String, bool, bool), usize>,
}

impl DistinctSources {
    fn index(
        &mut self,
        artefacts: &mut Vec<(String, Vec<u8>)>,
        stored: &str,
        limits: &wgpu::Limits,
        skinned: bool,
    ) -> usize {
        let input = (stored.to_owned(), two_decal_shapes(limits), skinned);
        if let Some(&index) = self.by_input.get(&input) {
            return index;
        }
        let geometry = if skinned {
            GeometryLayout::Skinned
        } else {
            GeometryLayout::Static
        };
        let text = compose_object_source(ContextText { source: stored }, limits, geometry);
        let next = self.by_text.len();
        let index = *self.by_text.entry(text).or_insert_with_key(|text| {
            artefacts.push((
                format!("context_source_{next:04}"),
                text.as_bytes().to_vec(),
            ));
            next
        });
        self.by_input.insert(input, index);
        index
    }
}

/// The explicit text of a context's entry. The caster's compare and bias are pipeline state,
/// not entry points, so the entry text names only the variant.
pub(crate) fn entry_key(entry: crate::object::program::Entry) -> &'static str {
    use crate::object::program::Entry;
    use worldrunner_render_plan::SceneBlendKind;
    match entry {
        Entry::Forward => "forward",
        Entry::Blend(SceneBlendKind::Straight, false) => "blend_straight",
        Entry::Blend(SceneBlendKind::Straight, true) => "blend_straight_depth_write",
        Entry::Blend(SceneBlendKind::Premultiplied, false) => "blend_premultiplied",
        Entry::Blend(SceneBlendKind::Premultiplied, true) => "blend_premultiplied_depth_write",
        Entry::Blend(SceneBlendKind::Additive, false) => "blend_additive",
        Entry::Blend(SceneBlendKind::Additive, true) => "blend_additive_depth_write",
        Entry::Contour => "contour",
        Entry::Caster(_) => "caster",
        Entry::Celestial => "celestial",
    }
}

/// The explicit text of an entry class, matching [`entry_key`] byte for byte.
fn entry_class_key(entry: EntryClass) -> &'static str {
    use worldrunner_render_plan::SceneBlendKind;
    match entry {
        EntryClass::Forward => "forward",
        EntryClass::Blend(SceneBlendKind::Straight, false) => "blend_straight",
        EntryClass::Blend(SceneBlendKind::Straight, true) => "blend_straight_depth_write",
        EntryClass::Blend(SceneBlendKind::Premultiplied, false) => "blend_premultiplied",
        EntryClass::Blend(SceneBlendKind::Premultiplied, true) => "blend_premultiplied_depth_write",
        EntryClass::Blend(SceneBlendKind::Additive, false) => "blend_additive",
        EntryClass::Blend(SceneBlendKind::Additive, true) => "blend_additive_depth_write",
        EntryClass::Contour => "contour",
        EntryClass::Caster => "caster",
    }
}

/// Composes every context of one group, or the refusal one of its contexts hits.
fn compose_group(
    artefacts: &mut Vec<(String, Vec<u8>)>,
    sources: &mut DistinctSources,
    config: &ObjectContextConfig,
    scene: ObjectSceneInputs,
    frame: &ObjectFrameInputs,
) -> Result<Vec<ComposedContext>, String> {
    let contexts =
        object_context_sources(config, scene, frame).map_err(|refusal| refusal.to_string())?;
    Ok(contexts
        .into_iter()
        .map(|(id, _, context)| ComposedContext {
            name: id.name(),
            entry: entry_class_key(context.entry),
            static_source: sources.index(artefacts, &context.source, &config.limits, false),
            skinned_source: (!context.previous_transforms)
                .then(|| sources.index(artefacts, &context.source, &config.limits, true)),
        })
        .collect())
}

/// The context sources of every configuration: one artefact per distinct composed source in
/// order of first appearance, a map from every configuration and context to its artefacts (or
/// the refusal the configuration hits), and the row, buildable, context and distinct counts.
pub(crate) fn push_context_artefacts(artefacts: &mut Vec<(String, Vec<u8>)>) {
    let mut sources = DistinctSources::default();
    let mut groups: BTreeMap<GroupKey, Result<Vec<ComposedContext>, String>> = BTreeMap::new();
    let mut map = String::new();
    let (mut rows, mut built, mut contexts) = (0usize, 0usize, 0usize);
    for (construction, device, receiver, frame) in configuration_set() {
        rows += 1;
        let key = configuration_key(construction, &device, receiver, frame);
        if let Err(reason) = buildable(construction, &device, frame) {
            writeln!(map, "{key} refused {reason}").expect("writing to a String cannot fail");
            continue;
        }
        let inputs = text_inputs(construction, &device, receiver, frame);
        let group = groups
            .entry((inputs.key(), two_decal_shapes(&device.limits)))
            .or_insert_with(|| {
                let (config, scene, frame_inputs) =
                    object_inputs(construction, &device, receiver, frame);
                compose_group(artefacts, &mut sources, &config, scene, &frame_inputs)
            });
        let list = match group {
            Ok(list) => list,
            Err(reason) => {
                writeln!(map, "{key} refused {reason}").expect("writing to a String cannot fail");
                continue;
            }
        };
        built += 1;
        for context in list.iter() {
            contexts += 1;
            let skinned = context
                .skinned_source
                .map_or_else(|| "refused".to_owned(), |index| index.to_string());
            writeln!(
                map,
                "{key} {} entry {} static {} skinned {skinned}",
                context.name, context.entry, context.static_source
            )
            .expect("writing to a String cannot fail");
        }
    }
    artefacts.push(("context_source_map".to_owned(), map.into_bytes()));
    let counts = format!(
        "rows {rows} buildable {built} contexts {contexts} distinct {}\n",
        sources.by_text.len()
    );
    artefacts.push(("context_counts".to_owned(), counts.into_bytes()));
}

/// The explicit text of one configuration's every axis value. No `Debug` text is digested.
pub(crate) fn configuration_key(
    construction: Construction,
    device: &DeviceRow,
    receiver: worldrunner_render_plan::SceneSsaoReceiver,
    frame: Frame,
) -> String {
    let backend = match device.backend {
        wgpu::Backend::Vulkan => "vulkan",
        wgpu::Backend::Gl => "gl",
        _ => unreachable!("only the enumerated backends appear here"),
    };
    let depth = depth_key(frame.depth);
    let receiver = receiver_key(receiver);
    let layout = layout_key(frame.receiver_layout);
    format!(
        "taa{} ssao{} refl{} recv{} tex{} {backend} depth={depth} rcv={receiver} layout={layout} diag{}",
        u8::from(construction.taa_velocity),
        u8::from(construction.ssao),
        u8::from(construction.reflections),
        u8::from(construction.receivers),
        device.limits.max_sampled_textures_per_shader_stage,
        u8::from(frame.diagnostics),
    )
}

pub(crate) fn depth_key(depth: crate::renderer::depth::DepthMode) -> &'static str {
    match depth {
        crate::renderer::depth::DepthMode::Independent => "independent",
        crate::renderer::depth::DepthMode::Shared => "shared",
        crate::renderer::depth::DepthMode::Prepass => "prepass",
        crate::renderer::depth::DepthMode::Reuse => "reuse",
    }
}

fn receiver_key(receiver: worldrunner_render_plan::SceneSsaoReceiver) -> &'static str {
    match receiver {
        worldrunner_render_plan::SceneSsaoReceiver::Nearest => "nearest",
        worldrunner_render_plan::SceneSsaoReceiver::DepthAwareGather => "gather",
    }
}

fn layout_key(layout: crate::scene_metadata::receiver::ReceiverLayout) -> &'static str {
    match layout {
        crate::scene_metadata::receiver::ReceiverLayout::Front => "front",
        crate::scene_metadata::receiver::ReceiverLayout::Opposing => "opposing",
    }
}
