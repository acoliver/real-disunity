//! Gather the world-space boxes of the managed renderer roster, preserving its ordering.
use crate::shadows::DisunityShadowCaster;
use crate::{DisunityResult, callbacks::mutate, physics::component, store::Session};
use glam::Vec3;
use std::mem::MaybeUninit;
use worldrunner_world_simulation::shadows::{CasterSource, LocalBounds};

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

fn gather(s: &Session, input: &DisunityShadowSource) -> Option<DisunityShadowCaster> {
    let caster = s.native.gather_shadow_caster(CasterSource {
        renderer: component(s, input.renderer).ok()?,
        filter: component(s, input.filter).ok(),
        skin_mesh: input.skin_mesh,
        skin_bounds: (input.has_skin_bounds != 0).then(|| LocalBounds {
            center: Vec3::new(input.center_x, input.center_y, input.center_z),
            extents: Vec3::new(input.extent_x, input.extent_y, input.extent_z),
        }),
        sprite_mode: input.sprite_mode,
    })?;
    Some(DisunityShadowCaster {
        renderer: input.renderer,
        min_x: caster.min.x,
        min_y: caster.min.y,
        min_z: caster.min.z,
        max_x: caster.max.x,
        max_y: caster.max.y,
        max_z: caster.max.z,
        casting_mode: caster.casting_mode,
        layer: caster.layer,
    })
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
    if written.is_null() || (sources.is_null() && count != 0) || (output.is_null() && capacity != 0)
    {
        return DisunityResult::invalid_argument();
    }
    let sources = if count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(sources, count as usize) }
    };
    let output = if capacity == 0 {
        &mut []
    } else {
        unsafe {
            std::slice::from_raw_parts_mut(
                output.cast::<MaybeUninit<DisunityShadowCaster>>(),
                capacity as usize,
            )
        }
    };
    mutate(world, |s| {
        let mut total = 0;
        for caster in sources.iter().filter_map(|input| gather(s, input)) {
            if let Some(slot) = output.get_mut(total) {
                slot.write(caster);
            }
            total += 1;
        }
        unsafe { *written = total as u32 };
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
