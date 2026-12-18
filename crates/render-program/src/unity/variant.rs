//! Choosing a program's compiled variant from the enabled keywords.

use std::collections::{BTreeMap, BTreeSet};

use worldrunner_unity_serialized::shader_program::PlayerSubProgram;

/// No variant matches the enabled keywords.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VariantError {
    #[error("no variant of {available} matches the keyword set {wanted:?}")]
    NoMatch { wanted: Vec<u16>, available: usize },
}

/// The variant whose keyword set equals the enabled keywords the stage declares, together with
/// the default of each required group the enabled keywords leave out. A keyword the stage does
/// not declare is ignored.
///
/// When a variant has exactly the enabled set, every required group already has an enabled
/// member, since each variant holds one member of every such group, so the defaults add nothing
/// and that variant is the one chosen.
///
/// # Errors
/// Fails when no variant has the completed keyword set. The error names the enabled keywords the
/// stage declares, as they were passed.
pub fn select_variant<'a, V>(
    variants: &'a [V],
    keywords: impl Fn(&V) -> &[u16],
    declared: &[u16],
    enabled: &BTreeSet<u16>,
) -> Result<&'a V, VariantError> {
    let entries = variants.iter().map(|variant| (keywords(variant), variant));
    VariantTable::new(entries, declared.iter().copied())
        .select(enabled)
        .copied()
}

/// A pass's variants indexed by exact keyword set, with the required groups ready to complete
/// the caller's enabled keywords. Duplicate sets select the first variant in the source list.
pub(super) struct VariantTable<P> {
    declared: BTreeSet<u16>,
    groups: Vec<BTreeSet<u16>>,
    variants: BTreeMap<BTreeSet<u16>, P>,
    available: usize,
}

impl<P> VariantTable<P> {
    pub(super) fn new<'a>(
        entries: impl Iterator<Item = (&'a [u16], P)>,
        declared: impl IntoIterator<Item = u16>,
    ) -> Self {
        let entries: Vec<_> = entries.collect();
        let sets: Vec<_> = entries.iter().map(|(set, _)| *set).collect();
        let groups = required_groups(&sets);
        let available = entries.len();
        let mut variants = BTreeMap::new();
        for (set, program) in entries {
            variants
                .entry(set.iter().copied().collect())
                .or_insert(program);
        }
        Self {
            declared: declared.into_iter().collect(),
            groups,
            variants,
            available,
        }
    }

    pub(super) fn declared(&self) -> &BTreeSet<u16> {
        &self.declared
    }

    pub(super) fn select(&self, enabled: &BTreeSet<u16>) -> Result<&P, VariantError> {
        let wanted = || enabled.intersection(&self.declared).copied();
        let mut completed: BTreeSet<_> = wanted().collect();
        completed.extend(
            self.groups
                .iter()
                .filter(|group| group.is_disjoint(enabled))
                .filter_map(|group| group.first().copied())
                .filter(|keyword| self.declared.contains(keyword)),
        );
        self.variants
            .get(&completed)
            .ok_or_else(|| VariantError::NoMatch {
                wanted: wanted().collect(),
                available: self.available,
            })
    }
}

/// The groups of which every variant must take one keyword.
///
/// A required group is two or more keywords that never occur together and of which every
/// variant has exactly one, such as `_MAIN_LIGHT_SHADOWS` and `_MAIN_LIGHT_SHADOWS_CASCADE` in
/// Old World's terrain passes. No variant lacks them, so a draw that enables none of the group
/// has no exact variant. The player then takes the group's first keyword, the one with the
/// lowest index (declaration order). The variant lists agree: in each pass of that player that
/// has such a group and 128 or more variants, the last variant of the list holds the first
/// keyword of each group and no other keyword. A keyword that every variant carries is a group
/// of one and a choice nobody makes, so it gets no default, and a group some variant lacks has
/// an off state of its own.
fn required_groups(sets: &[&[u16]]) -> Vec<BTreeSet<u16>> {
    let Some(first) = sets.first() else {
        return Vec::new();
    };
    let declared: BTreeSet<u16> = sets.iter().flat_map(|set| set.iter().copied()).collect();
    first
        .iter()
        .filter_map(|&keyword| required_group(sets, &declared, keyword))
        .collect()
}

/// The required group `keyword` belongs to: `keyword` and every keyword that no variant has
/// together with it, when each variant has exactly one of them.
fn required_group(
    sets: &[&[u16]],
    declared: &BTreeSet<u16>,
    keyword: u16,
) -> Option<BTreeSet<u16>> {
    let together: BTreeSet<u16> = sets
        .iter()
        .filter(|set| set.contains(&keyword))
        .flat_map(|set| set.iter().copied())
        .collect();
    let mut group: BTreeSet<u16> = declared.difference(&together).copied().collect();
    group.insert(keyword);
    let one_each = sets
        .iter()
        .all(|set| set.iter().filter(|member| group.contains(member)).count() == 1);
    (group.len() > 1 && one_each).then_some(group)
}

/// The keywords the player variants differ by: the ones they use.
///
/// The Unity 6 player stores every Vulkan variant of a pass on its vertex program, and that
/// program's state mask names stereo keywords that no variant uses while the variants differ by
/// fragment keywords. Declaring the mask's keywords would match every enabled keyword set against
/// the empty one and always take the variant with no keywords.
#[must_use]
pub fn declared_player_keywords<'a>(
    variants: impl IntoIterator<Item = &'a PlayerSubProgram>,
) -> Vec<u16> {
    let used: BTreeSet<u16> = variants
        .into_iter()
        .flat_map(|variant| variant.keyword_indices.iter().copied())
        .collect();
    used.into_iter().collect()
}
