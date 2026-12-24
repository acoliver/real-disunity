//! Bind group layouts from the resources stages declare and the modules' own resources.

use std::collections::BTreeMap;

use crate::binding::{
    BindingAddress, BindingSource, ResourceBinding, ResourceKind, ResourceLayout,
};
use crate::module::{StageKind, StageProgram};
use crate::program::ExternalSet;
use crate::reflect::Reflected;

/// One binding of a bind group.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    /// The descriptor set, which is the bind group index.
    pub set: u32,
    pub binding: u32,
    pub visibility: wgpu::ShaderStages,
    pub ty: wgpu::BindingType,
    /// Bytes a buffer binding must hold; zero for textures and samplers.
    pub min_size: u64,
    /// Where the binding's resource comes from. A slot sourced from an engine semantic is
    /// filled by an import of that name.
    pub source: BindingSource,
}

/// A binding a stage declares for itself but whose entry point does not use. It gets no slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnusedDeclaration {
    pub stage: StageKind,
    pub set: u32,
    pub binding: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LayoutError {
    /// A frontend could not turn its own declarations into a layout; the reason names why.
    #[error("{reason}")]
    Declaration { reason: String },
    #[error("set {set} binding {binding} is declared twice")]
    DuplicateDeclaration { set: u32, binding: u32 },
    #[error("the module uses {name} at set {set} binding {binding}, which nothing declares")]
    UndeclaredResource {
        set: u32,
        binding: u32,
        name: String,
    },
    #[error("set {set} binding {binding} is declared as {declared} but the module has {found}")]
    Mismatch {
        set: u32,
        binding: u32,
        declared: String,
        found: String,
    },
    #[error(
        "set {set} binding {binding} is visible to {declared:?} but a {needed:?} stage uses it"
    )]
    Visibility {
        set: u32,
        binding: u32,
        declared: wgpu::ShaderStages,
        needed: wgpu::ShaderStages,
    },
    #[error(
        "the shader samples the unfilterable float texture at set {texture_set} binding {texture} with the filtering sampler at set {sampler_set} binding {sampler}; declare the sampler non-filtering"
    )]
    FilteringSampler {
        texture_set: u32,
        texture: u32,
        sampler_set: u32,
        sampler: u32,
    },
    #[error("set {set} binding {binding} is {first} in one stage and {second} in another")]
    Conflict {
        set: u32,
        binding: u32,
        first: String,
        second: String,
    },
}

/// Every binding of a program's stages, merged.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgramLayout {
    slots: Vec<Slot>,
    unused: Vec<UnusedDeclaration>,
}

impl ProgramLayout {
    /// Merges the stages' bindings. A binding two stages share keeps one slot visible to both.
    /// A slot's size is the larger of what the shader needs and what its declaration asks for.
    ///
    /// # Errors
    /// Fails on a binding declared twice, a resource the module uses that nothing declares or
    /// that is declared as another kind or not visible to its stage, and stages that declare
    /// one binding differently.
    pub fn build(stages: &[&StageProgram]) -> Result<Self, LayoutError> {
        Self::build_in(stages, &[])
    }

    /// Like [`build`](Self::build), with the sets of `external` lent: they get no slot, and the
    /// resources the stages use at them are checked against the lent declarations instead of the
    /// stages' own. A stage's own declarations at a lent set are ignored.
    ///
    /// # Errors
    /// Also fails on a resource at a lent set that its declaration does not list or lists as
    /// another class, on a lent declaration repeated for one binding and on one that names
    /// another set than the one it is lent for.
    pub fn build_in(
        stages: &[&StageProgram],
        external: &[ExternalSet],
    ) -> Result<Self, LayoutError> {
        for lent in external {
            check_lent_declarations(lent)?;
        }
        let mut merged: BTreeMap<(u32, u32), Slot> = BTreeMap::new();
        let mut unused = Vec::new();
        for stage in stages {
            let declared = &stage.declarations().resources;
            check_unique(declared)?;
            for resource in stage.reflected() {
                if let Some(lent) = external.iter().find(|lent| lent.set == resource.set) {
                    check_lent(lent, resource)?;
                    continue;
                }
                let slot = stage_slot(stage.module().kind, declared, resource)?;
                merge(&mut merged, slot)?;
            }
            unused.extend(
                unused_declarations(stage)
                    .into_iter()
                    .filter(|unused| external.iter().all(|lent| lent.set != unused.set)),
            );
        }
        check_sampling(stages, &merged, external)?;
        Ok(Self {
            slots: merged.into_values().collect(),
            unused,
        })
    }

    /// The slots ordered by set and binding.
    #[must_use]
    pub fn slots(&self) -> &[Slot] {
        &self.slots
    }

    #[must_use]
    pub fn slot(&self, set: u32, binding: u32) -> Option<&Slot> {
        self.slots
            .iter()
            .find(|slot| slot.set == set && slot.binding == binding)
    }

    #[must_use]
    pub fn unused(&self) -> &[UnusedDeclaration] {
        &self.unused
    }
}

impl ResourceLayout {
    /// Builds one binding declaration from the resources the stages' entry points reflect.
    /// `declare` selects each resource's source, and may narrow its kind or ask for a larger
    /// buffer than the shader needs.
    ///
    /// # Errors
    /// Refusal and unsupported reflected binding types are `Declaration`; incompatible kinds
    /// are `Mismatch`; stages that disagree about a binding or name different sources for it are `Conflict`.
    pub fn from_stages(
        stages: &[&StageProgram],
        mut declare: impl FnMut(&str, ResourceKind) -> Result<(BindingSource, ResourceKind), String>,
    ) -> Result<Self, LayoutError> {
        let mut merged = BTreeMap::new();
        for stage in stages {
            for resource in stage.reflected() {
                let slot = reflected_slot(stage, resource, &mut declare)?;
                merge_reflected(&mut merged, slot)?;
            }
        }
        let bindings = merged
            .into_values()
            .map(slot_binding)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::new(bindings))
    }
}

fn slot_binding(slot: Slot) -> Result<ResourceBinding, LayoutError> {
    let kind = ResourceKind::of_binding_type(&slot.ty, slot.min_size).ok_or_else(|| {
        LayoutError::Declaration {
            reason: format!(
                "set {} binding {} has no ResourceKind",
                slot.set, slot.binding
            ),
        }
    })?;
    Ok(ResourceBinding {
        at: BindingAddress {
            set: slot.set,
            binding: slot.binding,
        },
        source: slot.source,
        visibility: slot.visibility,
        kind,
    })
}

/// Like [`merge`], for sources named once per stage: a named source is kept over `Unnamed` in
/// either order, and two different named sources conflict.
fn merge_reflected(
    merged: &mut BTreeMap<(u32, u32), Slot>,
    mut slot: Slot,
) -> Result<(), LayoutError> {
    if let Some(existing) = merged.get(&(slot.set, slot.binding)) {
        if slot.source == BindingSource::Unnamed {
            slot.source = existing.source.clone();
        } else if existing.source != BindingSource::Unnamed && existing.source != slot.source {
            return Err(LayoutError::Conflict {
                set: slot.set,
                binding: slot.binding,
                first: format!("{:?}", existing.source),
                second: format!("{:?}", slot.source),
            });
        }
    }
    merge(merged, slot)
}

fn reflected_slot(
    stage: &StageProgram,
    resource: &Reflected,
    declare: &mut impl FnMut(&str, ResourceKind) -> Result<(BindingSource, ResourceKind), String>,
) -> Result<Slot, LayoutError> {
    let at = BindingAddress {
        set: resource.set,
        binding: resource.binding,
    };
    let found =
        ResourceKind::of_binding_type(&resource.ty, resource.min_size).ok_or_else(|| {
            LayoutError::Declaration {
                reason: format!(
                    "resource {} at set {} binding {} has no ResourceKind",
                    resource.name, at.set, at.binding
                ),
            }
        })?;
    let (source, kind) =
        declare(&resource.name, found).map_err(|reason| LayoutError::Declaration {
            reason: format!(
                "resource {} at set {} binding {}: {reason}",
                resource.name, at.set, at.binding
            ),
        })?;
    if !kind.matches(&resource.ty) {
        return Err(LayoutError::Mismatch {
            set: at.set,
            binding: at.binding,
            declared: format!("{kind:?}"),
            found: format!("{found:?}"),
        });
    }
    Ok(Slot {
        set: at.set,
        binding: at.binding,
        visibility: stage.module().kind.visibility(),
        ty: kind.refine(&resource.ty),
        min_size: resource.min_size.max(kind.min_size()),
        source,
    })
}

/// A texture declared unfilterable is not sampled with a sampler declared filtering: wgpu refuses
/// the pair when it creates the pipeline, and this names it first.
fn check_sampling(
    stages: &[&StageProgram],
    merged: &BTreeMap<(u32, u32), Slot>,
    external: &[ExternalSet],
) -> Result<(), LayoutError> {
    let declared = |(set, binding): (u32, u32)| match external.iter().find(|lent| lent.set == set) {
        Some(lent) => lent
            .bindings
            .find(BindingAddress { set, binding })
            .map(|found| found.kind.binding_type()),
        None => merged.get(&(set, binding)).map(|slot| slot.ty),
    };
    for stage in stages {
        for pair in stage.sampling_pairs() {
            if let (
                Some(wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    ..
                }),
                Some(wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ) = (declared(pair.texture), declared(pair.sampler))
            {
                return Err(LayoutError::FilteringSampler {
                    texture_set: pair.texture.0,
                    texture: pair.texture.1,
                    sampler_set: pair.sampler.0,
                    sampler: pair.sampler.1,
                });
            }
        }
    }
    Ok(())
}

pub(crate) fn check_unique(declared: &ResourceLayout) -> Result<(), LayoutError> {
    for (index, binding) in declared.bindings.iter().enumerate() {
        if declared.bindings[..index]
            .iter()
            .any(|b| b.at == binding.at)
        {
            return Err(LayoutError::DuplicateDeclaration {
                set: binding.at.set,
                binding: binding.at.binding,
            });
        }
    }
    Ok(())
}

fn check_lent_declarations(lent: &ExternalSet) -> Result<(), LayoutError> {
    check_unique(&lent.bindings)?;
    match lent.bindings.bindings.iter().find(|b| b.at.set != lent.set) {
        Some(stray) => Err(LayoutError::Declaration {
            reason: format!(
                "set {} is lent, and its declaration lists set {} binding {}",
                lent.set, stray.at.set, stray.at.binding
            ),
        }),
        None => Ok(()),
    }
}

/// A resource a stage uses at a lent set must be listed there as the same class.
fn check_lent(lent: &ExternalSet, resource: &Reflected) -> Result<(), LayoutError> {
    let at = BindingAddress {
        set: resource.set,
        binding: resource.binding,
    };
    let found = lent
        .bindings
        .find(at)
        .ok_or_else(|| LayoutError::UndeclaredResource {
            set: at.set,
            binding: at.binding,
            name: resource.name.clone(),
        })?;
    if found.kind.same_class(&resource.ty) {
        return Ok(());
    }
    Err(LayoutError::Mismatch {
        set: at.set,
        binding: at.binding,
        declared: format!("{:?}", found.kind),
        found: format!("{:?}", resource.ty),
    })
}

fn stage_slot(
    stage: StageKind,
    declared: &ResourceLayout,
    resource: &Reflected,
) -> Result<Slot, LayoutError> {
    let at = BindingAddress {
        set: resource.set,
        binding: resource.binding,
    };
    let found = declared
        .find(at)
        .ok_or_else(|| LayoutError::UndeclaredResource {
            set: at.set,
            binding: at.binding,
            name: resource.name.clone(),
        })?;
    if !found.kind.matches(&resource.ty) {
        return Err(LayoutError::Mismatch {
            set: at.set,
            binding: at.binding,
            declared: format!("{:?}", found.kind),
            found: format!("{:?}", resource.ty),
        });
    }
    if !found.visibility.contains(stage.visibility()) {
        return Err(LayoutError::Visibility {
            set: at.set,
            binding: at.binding,
            declared: found.visibility,
            needed: stage.visibility(),
        });
    }
    Ok(Slot {
        set: at.set,
        binding: at.binding,
        visibility: found.visibility,
        ty: found.kind.refine(&resource.ty),
        min_size: resource.min_size.max(found.kind.min_size()),
        source: found.source.clone(),
    })
}

fn merge(merged: &mut BTreeMap<(u32, u32), Slot>, slot: Slot) -> Result<(), LayoutError> {
    let Some(existing) = merged.get_mut(&(slot.set, slot.binding)) else {
        merged.insert((slot.set, slot.binding), slot);
        return Ok(());
    };
    if existing.ty != slot.ty {
        return Err(LayoutError::Conflict {
            set: slot.set,
            binding: slot.binding,
            first: format!("{:?}", existing.ty),
            second: format!("{:?}", slot.ty),
        });
    }
    match (&existing.source, &slot.source) {
        (BindingSource::Engine(first), BindingSource::Engine(second)) if first != second => {
            return Err(LayoutError::Conflict {
                set: slot.set,
                binding: slot.binding,
                first: format!("engine value {first}"),
                second: format!("engine value {second}"),
            });
        }
        (BindingSource::Engine(_), _) => {}
        _ => existing.source = slot.source,
    }
    existing.visibility |= slot.visibility;
    existing.min_size = existing.min_size.max(slot.min_size);
    Ok(())
}

fn unused_declarations(stage: &StageProgram) -> Vec<UnusedDeclaration> {
    let kind = stage.module().kind;
    stage
        .declarations()
        .resources
        .bindings
        .iter()
        .filter(|declared| declared.visibility.intersects(kind.visibility()))
        .filter(|declared| !used_by(stage, declared))
        .map(|declared| UnusedDeclaration {
            stage: kind,
            set: declared.at.set,
            binding: declared.at.binding,
        })
        .collect()
}

fn used_by(stage: &StageProgram, declared: &ResourceBinding) -> bool {
    stage
        .reflected()
        .iter()
        .any(|r| r.set == declared.at.set && r.binding == declared.at.binding)
}
