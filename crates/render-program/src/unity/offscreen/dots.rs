//! Instances a game shader reads from a raw buffer: the DOTS instancing form.
//!
//! A game that draws many instances of one mesh with a batch renderer fills a raw buffer with the
//! per-instance values (matrices, colours), tells each property where its values start with a
//! metadata word, and names the instances to draw. The shader's `DOTS_INSTANCING_ON` variant reads
//! them through these things, each found here by the name the variant declares:
//!
//! - the raw buffer `unity_DOTSInstanceData`, a read-only storage buffer;
//! - the metadata blocks, whose members `unity_DOTSInstancing<type><size>_Metadata<property>` each
//!   hold one word: the game's word for `<property>`, copied as it is;
//! - the visibility block, a struct array `unity_DOTSVisibleInstances` whose element `k` holds in
//!   `VisibleData.x` the index of the instance the draw's instance `k` shows;
//! - the block `unity_DOTSInstanceGlobalValues`, whose member `unity_DOTS_<name>` holds the value
//!   the variant reads for the builtin `unity_<name>` (the ambient spherical harmonics and the
//!   reflection decode) when the batch gives no per-instance value for it: the value the
//!   builtin has for any other draw.
//!
//! The host does not read the raw buffer or interpret a metadata word.

use crate::properties::{PropertySet, PropertyValue, lookup};
use crate::resources::BufferHandle;
use crate::unity::buffers::BufferLayout;
use crate::unity::dots_window::INSTANCE_DATA;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;

use crate::ids::{MaterialId, RendererId};

use super::defaults::DefaultBuffers;
use super::error::OffscreenError;
use super::frame::{DotsBatch, Instances, OffscreenFrame, Record};
use super::plan::{ProgramEntry, Services};
use super::steps::{Look, planned_draw};

/// The keyword of the variant that reads instances from a raw buffer.
pub(super) const KEYWORD: &str = "DOTS_INSTANCING_ON";

const VISIBILITY_BLOCK: &str = "UnityInstancingDOTS_InstanceVisibility";
const INDIRECT_VISIBILITY: &str = "unity_DOTSInstancing_IndirectInstanceVisibility";
const VISIBLE_MEMBER: &str = "VisibleData";
const METADATA_BLOCKS: [&str; 2] = [
    "UnityDOTSInstancing_BuiltinPropertyMetadata",
    "UnityDOTSInstancing_MaterialPropertyMetadata",
];
/// The block of the values a variant reads for a builtin when no instance gives one, and the
/// prefix of its members: `unity_DOTS_<name>` is the value of the builtin `unity_<name>`.
const GLOBAL_VALUES_BLOCK: &str = "unity_DOTSInstanceGlobalValues";
const GLOBAL_VALUE_PREFIX: &str = "unity_DOTS_";
const MEMBER_PREFIX: &str = "unity_DOTSInstancing";
const METADATA_TAG: &str = "_Metadata";

/// Whether a list of the frame draws a batch.
pub(super) fn frame_has_batch(frame: &OffscreenFrame) -> bool {
    frame.records.iter().any(|record| match record {
        Record::Draws(list) => list
            .draws
            .iter()
            .any(|item| matches!(item.instances, Instances::Dots(_))),
        _ => false,
    })
}

/// A batch and the instances one draw of it makes: the visible instances from index `from` on.
#[derive(Clone, Copy)]
pub(super) struct DotsDraw<'a> {
    pub(super) batch: &'a DotsBatch,
    pub(super) from: usize,
}

impl DotsDraw<'_> {
    pub(super) fn size_class(self) -> u64 {
        let window = &self.batch.window;
        let len = window.end.saturating_sub(window.start);
        len.checked_next_power_of_two().unwrap_or(u64::MAX)
    }

    /// The buffer and the bytes of it the variant's raw-buffer slot `name` reads, if the batch
    /// gives that slot its data.
    pub(super) fn buffer(&self, name: &str) -> Option<(BufferHandle, Range<u64>)> {
        (name == INSTANCE_DATA).then(|| (self.batch.buffer, self.batch.window.clone()))
    }

    /// The buffer the slot `name` reads when nothing gives it one: the indirect visibility the
    /// batch has none of reads zeros.
    pub(super) fn placeholder(name: &str, defaults: DefaultBuffers) -> Option<BufferHandle> {
        if name == INDIRECT_VISIBILITY {
            defaults.indirect_visibility()
        } else {
            None
        }
    }

    /// The visible indexes this draw shows: those from `from` on, as many as `capacity` holds.
    pub(super) fn indexes(&self, capacity: usize) -> &[u32] {
        let rest = &self.batch.visible[self.from..];
        &rest[..rest.len().min(capacity)]
    }

    /// The values the members of the constant block `layout` take from the batch: the game's
    /// words for the metadata members, the draw's visible indexes for the visibility block, and
    /// for the block of global values the value `layers` give the builtin each member is the
    /// default of.
    ///
    /// # Errors
    /// Fails on a member whose name is an index no table lists.
    pub(super) fn values(
        &self,
        layout: &BufferLayout,
        layers: &[&PropertySet],
    ) -> Result<PropertySet, OffscreenError> {
        let mut set = PropertySet::new();
        let block = layout.name.resolve(&[])?;
        if METADATA_BLOCKS.contains(&block) {
            for member in &layout.members {
                let name = member.name.resolve(&[])?;
                if let Some(word) = self.word(name) {
                    set.set(name, PropertyValue::Int(word.cast_signed()));
                }
            }
        } else if block == VISIBILITY_BLOCK {
            let indexes = self
                .indexes(capacity(layout)?)
                .iter()
                .map(|index| [index.cast_signed(), 0, 0, 0])
                .collect();
            set.set(VISIBLE_MEMBER, PropertyValue::IntVectorArray(indexes));
        } else if block == GLOBAL_VALUES_BLOCK {
            for member in &layout.members {
                let name = member.name.resolve(&[])?;
                let builtin = name.strip_prefix(GLOBAL_VALUE_PREFIX).map(builtin_name);
                if let Some(value) = builtin.and_then(|builtin| lookup(layers, builtin)) {
                    set.set(name, value.clone());
                }
            }
        }
        Ok(set)
    }

    /// The word the game gave the property that metadata member `member` is named for.
    fn word(&self, member: &str) -> Option<u32> {
        let (_, property) = member
            .strip_prefix(MEMBER_PREFIX)?
            .split_once(METADATA_TAG)?;
        self.batch
            .metadata
            .iter()
            .find_map(|(name, word)| (name == property).then_some(*word))
    }
}

/// How many instances one draw of the variant `entry` can show: the length of the visibility
/// block's struct array. A variant with no such block shows as many as it is given.
fn block_capacity(entry: &ProgramEntry) -> Result<usize, OffscreenError> {
    for target in &entry.constants {
        if target.buffer.name.resolve(&[])? == VISIBILITY_BLOCK {
            return capacity(&target.buffer);
        }
    }
    Ok(usize::MAX)
}

fn capacity(layout: &BufferLayout) -> Result<usize, OffscreenError> {
    let placement = layout.struct_placement(&[])?;
    Ok(placement.map_or(usize::MAX, |(_, placement)| placement.count))
}

/// The draws of a batch: one for each run of visible instances that fits the variant's
/// visibility block, in order. The instance index of a draw starts at 0, so each draw's block
/// holds the indexes of its own run.
///
/// # Errors
/// Fails with the refusal that planning a draw gives. A draw left out for a counted cause ends
/// the batch's draws there.
pub(super) fn draws(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    look: &Look<'_>,
    material: MaterialId,
    renderer: RendererId,
    slot: usize,
    batch: &DotsBatch,
) -> Result<(), OffscreenError> {
    let mut from = 0;
    while from < batch.visible.len() {
        let dots = DotsDraw { batch, from };
        let look = Look {
            dots: Some(dots),
            ..*look
        };
        let Some(index) = planned_draw(svc, frame, &look, (material, renderer, slot))? else {
            break;
        };
        let draw = &svc.draws.camera[index.0];
        let entry = &svc.draws.plan(draw.plan).entry;
        let taken = dots.indexes(block_capacity(entry)?).len();
        let count = u32::try_from(taken).map_err(|_| {
            OffscreenError::Unknown("fewer than 2^32 instances in one draw".to_owned())
        })?;
        svc.draws.camera[index.0].instances = 0..count;
        from += taken;
    }
    Ok(())
}

thread_local! {
    static BUILTIN_NAMES: RefCell<HashMap<String, &'static str>> = RefCell::new(HashMap::new());
}

/// The builtin `unity_<rest>` that the member `unity_DOTS_<rest>` holds the default of. Each name
/// is built once for the thread: a draw asks for the same few members every time.
fn builtin_name(rest: &str) -> &'static str {
    BUILTIN_NAMES.with_borrow_mut(|names| {
        if let Some(held) = names.get(rest) {
            return *held;
        }
        #[cfg(test)]
        tests::BUILT.with(|count| count.set(count.get() + 1));
        let name: &'static str = Box::leak(format!("unity_{rest}").into_boxed_str());
        names.insert(rest.to_owned(), name);
        name
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::unity::buffers::{Kind, Member, ParamName};

    thread_local! {
        pub(super) static BUILT: Cell<usize> = const { Cell::new(0) };
    }

    fn member(name: &str, offset: i32) -> Member {
        Member {
            name: ParamName::Named(name.to_owned()),
            kind: Kind::Float,
            rows: 1,
            columns: 4,
            matrix: false,
            array_size: 0,
            offset,
        }
    }

    fn global_values() -> BufferLayout {
        BufferLayout {
            name: ParamName::Named(GLOBAL_VALUES_BLOCK.to_owned()),
            size: 48,
            members: vec![
                member("unity_DOTS_SHAr", 0),
                member("unity_DOTS_SHAg", 16),
                member("unity_DOTS_Unlisted", 32),
                member("unrelated", 48),
            ],
            structs: Vec::new(),
            editor_structs: Vec::new(),
        }
    }

    fn batch() -> DotsBatch {
        DotsBatch {
            buffer: BufferHandle::for_test(1),
            window: 0..16,
            metadata: Vec::new(),
            visible: vec![0],
        }
    }

    fn builtins() -> PropertySet {
        let mut set = PropertySet::new();
        set.set("unity_SHAr", PropertyValue::Vector([1.0, 2.0, 3.0, 4.0]));
        set.set("unity_SHAg", PropertyValue::Vector([5.0, 6.0, 7.0, 8.0]));
        set.set("unrelated", PropertyValue::Vector([9.0; 4]));
        set
    }

    #[test]
    fn the_global_values_block_takes_the_builtin_each_member_is_the_default_of() {
        let batch = batch();
        let draw = DotsDraw {
            batch: &batch,
            from: 0,
        };
        let builtins = builtins();
        let values = draw.values(&global_values(), &[&builtins]).unwrap();
        assert_eq!(
            values.get("unity_DOTS_SHAr"),
            Some(&PropertyValue::Vector([1.0, 2.0, 3.0, 4.0]))
        );
        assert_eq!(
            values.get("unity_DOTS_SHAg"),
            Some(&PropertyValue::Vector([5.0, 6.0, 7.0, 8.0]))
        );
        assert_eq!(values.get("unity_DOTS_Unlisted"), None);
        assert_eq!(values.get("unrelated"), None);
    }

    #[test]
    fn the_names_of_the_builtins_are_built_once_for_the_members_of_a_block() {
        let batch = batch();
        let draw = DotsDraw {
            batch: &batch,
            from: 0,
        };
        let builtins = builtins();
        let layout = global_values();
        let first = draw.values(&layout, &[&builtins]).unwrap();
        let built = BUILT.with(Cell::get);
        assert!(built > 0, "the first draw names its builtins");
        let second = draw.values(&layout, &[&builtins]).unwrap();
        assert_eq!(BUILT.with(Cell::get), built, "the second draw builds none");
        assert_eq!(first, second);
    }
}
