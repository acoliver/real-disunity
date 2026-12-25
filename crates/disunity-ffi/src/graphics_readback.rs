//! Reading pixels back from a render texture. The script records a request for a rectangle of a
//! render texture; the host executes the work before it, reads the rectangle and writes the
//! texels into the world; the script takes them. The world validates and keeps the answer, and
//! this file checks the pointers and forwards.
use crate::{DisunityResult, abi::result_code, callbacks::mutate};
use worldrunner_world_simulation::graphics::RenderTextureId;

/// Records a read of the `width` by `height` texels of mip 0 of a render texture whose bottom
/// left texel is at (`x`, `y`), and writes the id of the request to `request`. The rectangle must
/// be non-empty and inside the texture. The host answers with `width * height * 4` floats (red,
/// green, blue, alpha per texel, bottom row first, as the texture stores them).
///
/// # Safety
/// `request` is writable for one value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_render_texture_read_pixels(
    world: u64,
    texture: u64,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    request: *mut u64,
) -> DisunityResult {
    if request.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let id = s.native.request_texture_pixels(
            RenderTextureId::from_bits(texture),
            x,
            y,
            width,
            height,
        )?;
        // SAFETY: The caller guarantees `request` is writable for one u64, and the null check above rejects null.
        unsafe { *request = id };
        Ok(())
    })
}

/// Writes the texels the host read for a request: `count` floats, which must be the request's
/// `width * height * 4`. A rejected call changes nothing and leaves the request open.
///
/// # Safety
/// `data` is readable for `count` floats, or null when `count` is zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_render_texture_pixels_write(
    world: u64,
    request: u64,
    data: *const f32,
    count: u32,
) -> DisunityResult {
    if count > 0 && data.is_null() {
        return DisunityResult::invalid_argument();
    }
    let texels: &[f32] = if count == 0 {
        &[]
    } else {
        // SAFETY: The caller guarantees `data` is readable for `count` floats, and the check above rejects null for a nonzero count.
        unsafe { std::slice::from_raw_parts(data, count as usize) }
    };
    mutate(world, |s| {
        s.native.write_texture_pixels(request, texels)?;
        Ok(())
    })
}

/// Takes an answer and visits its RGBA floats outside the world lock. Taking closes the
/// request. Unanswered, unknown and already-taken requests succeed without a visit.
/// # Safety
/// `visit` must be callable with `context` and may only use the float pointer during the call.
/// It must not unwind across the ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_render_texture_pixels_take(
    world: u64,
    request: u64,
    visit: Option<unsafe extern "C" fn(*mut std::ffi::c_void, *const f32, u32)>,
    context: *mut std::ffi::c_void,
) -> DisunityResult {
    let Some(visit) = visit else {
        return DisunityResult::invalid_argument();
    };
    let mut answer = None;
    let result = mutate(world, |s| {
        answer = s.native.take_texture_pixels(request);
        Ok(())
    });
    if let Some(floats) = answer {
        let Ok(count) = u32::try_from(floats.len()) else {
            return DisunityResult {
                code: result_code::BUDGET,
                detail: 0,
            };
        };
        // SAFETY: The callback contract guarantees `visit` is callable and uses `floats` only during this call; the owned vector remains alive until it returns.
        unsafe { visit(context, floats.as_ptr(), count) };
    }
    result
}
