//! Gather the world-space boxes of the managed renderer roster, preserving its ordering.
use crate::shadows::DisunityShadowCaster;
use crate::{DisunityResult, bindings::ComponentBindings, callbacks::mutate};
use glam::Vec3;
use std::mem::MaybeUninit;
use worldrunner_world_simulation::shadows::{CasterSource, LocalBounds, ShadowCaster};

/// Managed renderer identity and the compatibility state that determines its local bounds.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityShadowSource {
    pub renderer: u64,
    pub filter: u64,
    pub skin_mesh: u64,
    pub has_skin_bounds: u32,
    pub sprite_mode: u32,
    pub center_x: f32,
    pub center_y: f32,
    pub center_z: f32,
    pub extent_x: f32,
    pub extent_y: f32,
    pub extent_z: f32,
}

impl DisunityShadowSource {
    fn resolve(&self, components: &ComponentBindings) -> Option<(u64, CasterSource)> {
        let renderer = components.get(&self.renderer).copied()?;
        let source = CasterSource {
            renderer,
            filter: components.get(&self.filter).copied(),
            skin_mesh: self.skin_mesh,
            skin_bounds: (self.has_skin_bounds != 0).then(|| LocalBounds {
                center: Vec3::new(self.center_x, self.center_y, self.center_z),
                extents: Vec3::new(self.extent_x, self.extent_y, self.extent_z),
            }),
            sprite_mode: self.sprite_mode,
        };
        Some((self.renderer, source))
    }
}

fn encode_caster(renderer: u64, caster: ShadowCaster) -> DisunityShadowCaster {
    DisunityShadowCaster {
        renderer,
        min_x: caster.min.x,
        min_y: caster.min.y,
        min_z: caster.min.z,
        max_x: caster.max.x,
        max_y: caster.max.y,
        max_z: caster.max.z,
        casting_mode: caster.casting_mode,
        layer: caster.layer,
    }
}

/// Counts or writes eligible casters in input order. A short buffer receives a prefix and `written`
/// receives the full required count. Capacity equal to the input count always suffices.
/// # Safety
/// Buffers must be aligned, non-overlapping and valid for their specified lengths (or null for
/// a zero length). `written` is writable for one count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_shadow_casters(
    world: u64,
    sources: *const DisunityShadowSource,
    count: u32,
    output: *mut DisunityShadowCaster,
    capacity: u32,
    written: *mut u32,
) -> DisunityResult {
    // Null/MAX retains the roster. For this single-reader protocol, written == MAX
    // leaves the reader's last complete result current and the output buffer untouched.
    let retained = sources.is_null() && count == u32::MAX;
    if written.is_null()
        || (sources.is_null() && count != 0 && !retained)
        || (!sources.is_null() && count == u32::MAX)
        || (output.is_null() && capacity != 0)
    {
        return DisunityResult::invalid_argument();
    }
    let sources = if retained || count == 0 {
        &[]
    } else {
        // SAFETY: `sources` is non-null and readable for `count` records, as checked above.
        unsafe { std::slice::from_raw_parts(sources, count as usize) }
    };
    let output = if capacity == 0 {
        &mut []
    } else {
        // SAFETY: `output` is non-null and writable for `capacity` records, as checked above.
        unsafe {
            std::slice::from_raw_parts_mut(
                output.cast::<MaybeUninit<DisunityShadowCaster>>(),
                capacity as usize,
            )
        }
    };
    mutate(world, |s| {
        let mut total = 0;
        let roster = (!retained).then(|| {
            sources
                .iter()
                .filter_map(|input| input.resolve(&s.dispatch.components))
        });
        let emitted = s.native.visit_shadow_casters(roster, |renderer, caster| {
            let slot = output.get_mut(total);
            total += 1;
            slot.map(|slot| slot.write(encode_caster(renderer, caster)))
                .is_some()
        });
        // SAFETY: `written` is non-null and writable for one value, as checked above.
        unsafe { *written = if emitted { total as u32 } else { u32::MAX } };
        Ok(())
    })
}

/// Stores a mesh's current local bounds under its managed instance identity.
/// # Safety
/// `values` must be readable for six floats: center xyz followed by extents xyz.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_shadow_mesh_bounds_write(
    world: u64,
    mesh: u64,
    values: *const f32,
) -> DisunityResult {
    if mesh == 0 || values.is_null() {
        return DisunityResult::invalid_argument();
    }
    // SAFETY: `values` is non-null and readable for six floats, as checked above.
    let values = unsafe { std::slice::from_raw_parts(values, 6) };
    mutate(world, |s| {
        s.native.set_shadow_mesh_bounds(
            mesh,
            LocalBounds {
                center: Vec3::from_slice(values),
                extents: Vec3::from_slice(&values[3..]),
            },
        );
        Ok(())
    })
}
