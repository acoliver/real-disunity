//! A record of the plans a frame hands to the executor, for the tests that pin the stock
//! schedule. Each plan is described by its entries in submission order, the attachments each
//! entry names with how it loads them, and the effects the planned features declare.
use std::cell::RefCell;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, BorrowedFeature, PassDeclaration, ResourceRef,
};

/// One plan as the executor received it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SubmittedPlan {
    /// A depth prefix, which the frame's own plan then lists again and skips.
    pub prefix: bool,
    pub passes: Vec<String>,
    pub effects: Vec<&'static str>,
}

thread_local! {
    static SUBMITTED: RefCell<Vec<SubmittedPlan>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn record(prefix: bool, passes: &[PassDeclaration], features: &[BorrowedFeature<'_>]) {
    let plan = SubmittedPlan {
        prefix,
        passes: passes.iter().map(describe).collect(),
        effects: features
            .iter()
            .flat_map(|feature| feature.declaration.effects.iter().copied())
            .collect(),
    };
    SUBMITTED.with_borrow_mut(|plans| plans.push(plan));
}

/// The plans recorded on this thread since the last call.
pub(crate) fn take() -> Vec<SubmittedPlan> {
    SUBMITTED.with_borrow_mut(std::mem::take)
}

fn resource(resource: ResourceRef) -> String {
    let mut text = resource.name.to_owned();
    for (tag, value) in [
        ('v', resource.version),
        ('m', resource.mip),
        ('l', resource.layer),
    ] {
        if value != 0 {
            text.extend(['@', tag]);
            text.push_str(&value.to_string());
        }
    }
    text
}

fn attachment(attachment: &AttachmentDeclaration) -> String {
    let load = match attachment.load {
        AttachmentLoad::Load => 'L',
        AttachmentLoad::ClearColor(_) | AttachmentLoad::ClearDepth(_) => 'C',
    };
    let read_only = if attachment.read_only { "!ro" } else { "" };
    format!("{}:{load}{read_only}", resource(attachment.resource))
}

/// `Slot#occurrence colour,more... / depth`, naming each attachment and its load.
fn describe(pass: &PassDeclaration) -> String {
    let colours: Vec<_> = pass
        .color
        .iter()
        .chain(&pass.additional_colors)
        .map(attachment)
        .collect();
    let depth = pass.depth.as_ref().map_or_else(String::new, attachment);
    format!(
        "{:?}#{} {} / {}",
        pass.slot,
        pass.occurrence,
        colours.join(","),
        depth
    )
}

/// One plan as a test pins it.
pub(crate) struct Pin {
    pub prefix: bool,
    pub passes: &'static [&'static str],
    pub effects: &'static [&'static str],
}

/// The plans as a pin list, for taking a new pin from a frame.
fn source(plans: &[SubmittedPlan]) -> String {
    use std::fmt::Write;
    let mut text = String::from("&[\n");
    for plan in plans {
        let _ = write!(
            text,
            "    Pin {{\n        prefix: {},\n        passes: &[\n",
            plan.prefix
        );
        for pass in &plan.passes {
            let _ = writeln!(text, "            {pass:?},");
        }
        let _ = write!(
            text,
            "        ],\n        effects: &{:?},\n    }},\n",
            plan.effects
        );
    }
    text.push_str("]\n");
    text
}

/// Asserts that the plans a frame submitted are the pinned ones, or prints the pins it submits.
pub(crate) fn assert_pinned(name: &str, actual: &[SubmittedPlan], pinned: &[Pin]) {
    let matches = actual.len() == pinned.len()
        && actual.iter().zip(pinned).all(|(actual, pin)| {
            actual.prefix == pin.prefix
                && actual.passes == pin.passes
                && actual.effects == pin.effects
        });
    assert!(
        matches,
        "{name}: the submitted plans differ from the pins; the frame now submits\n{}",
        source(actual)
    );
}

thread_local! {
    static MISPLACED_WRITER: std::cell::Cell<Option<worldrunner_render_post::PassSlot>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn move_after_stock_alpha(writer: worldrunner_render_post::PassSlot) {
    MISPLACED_WRITER.set(Some(writer));
}

pub(super) fn misplaced_writer(passes: &[PassDeclaration]) -> Option<Vec<PassDeclaration>> {
    use worldrunner_render_post::PassEntry;
    let writer = MISPLACED_WRITER.take()?;
    let mut passes = passes.to_vec();
    let index = passes.iter().position(|pass| pass.slot == writer).unwrap();
    let writer = passes.remove(index);
    let alpha = passes
        .iter()
        .position(|pass| pass.entry() == PassEntry::STOCK_MESH_ALPHA)
        .unwrap();
    assert!(index <= alpha);
    passes.insert(alpha + 1, writer);
    Some(passes)
}
