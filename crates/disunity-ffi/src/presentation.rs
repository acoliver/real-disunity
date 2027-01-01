//! Bounded copy-out of native renderer state and its full world matrices.
use crate::{
    DisunityResult,
    callbacks::{mutate, read},
    sprites::{DisunitySprite, encode},
};
use crate::{
    presentation_decide::{Decided, Prepare, decide},
    presentation_profile::{self as profiling, PrepareProfile, timed_ns},
};
use worldrunner_world_simulation::ComponentDesc;
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityMatrix {
    pub m0: f32,
    pub m1: f32,
    pub m2: f32,
    pub m3: f32,
    pub m4: f32,
    pub m5: f32,
    pub m6: f32,
    pub m7: f32,
    pub m8: f32,
    pub m9: f32,
    pub m10: f32,
    pub m11: f32,
    pub m12: f32,
    pub m13: f32,
    pub m14: f32,
    pub m15: f32,
}
/// # Safety
/// Both output arrays are writable for capacity records; written is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_world_export_sprites(
    world: u64,
    sprites: *mut DisunitySprite,
    matrices: *mut DisunityMatrix,
    capacity: u32,
    written: *mut u32,
) -> DisunityResult {
    if written.is_null() || (capacity > 0 && (sprites.is_null() || matrices.is_null())) {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let mut rows = vec![];
        let lighting =
            worldrunner_world_simulation::presentation::lighting::GlobalLighting::from_world(
                &s.native,
            )?;
        for component in s.native.published_components() {
            let ComponentDesc::Sprite(renderer) = &component.desc else {
                continue;
            };
            let mut renderer = renderer.clone();
            if !s
                .native
                .active_in_hierarchy(component.object)
                .map_err(crate::errors::AbiError::from)?
            {
                continue;
            }
            let matrix = s
                .native
                .world_matrix(component.object)
                .map_err(crate::errors::AbiError::from)?
                .to_cols_array();
            renderer.color = lighting.color(&renderer);
            rows.push((encode(&renderer), matrix));
        }
        // SAFETY: The caller guarantees `written` is writable for one value, and the check above rejects null.
        unsafe { *written = u32::try_from(rows.len()).map_err(|_| "sprite count overflow")? };
        if capacity == 0 {
            return Ok(());
        }
        if (capacity as usize) < rows.len() {
            return Err("sprite copy capacity is too small".into());
        }
        for (index, (sprite, matrix)) in rows.into_iter().enumerate() {
            let row = DisunityMatrix::from(matrix);
            // SAFETY: `sprites` and `matrices` are non-null and writable for `capacity` records by the caller contract; capacity covers all rows.
            unsafe {
                sprites.add(index).write(sprite);
                matrices.add(index).write(row);
            }
        }
        Ok(())
    })
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityPresentation {
    pub present: u32,
    pub quads: u32,
    pub textures: u32,
    /// How many mesh renderers the frame shows; read them with `disunity_presentation_mesh_object`.
    pub mesh_objects: u32,
    pub width: u32,
    pub height: u32,
    /// 0 for an orthographic lens, 1 for a perspective lens.
    pub lens: u32,
    pub eye_x: f64,
    pub eye_y: f64,
    pub eye_z: f64,
    pub forward_x: f64,
    pub forward_y: f64,
    pub forward_z: f64,
    pub up_x: f64,
    pub up_y: f64,
    pub up_z: f64,
    pub half_height: f64,
    pub near: f64,
    pub far: f64,
    /// Vertical field of view in radians; zero for an orthographic lens.
    pub vertical_fov: f64,
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityPrepareFromBase {
    pub revision: u32,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub glyph_floor: u64,
    pub token: u64,
    pub status: u32,
}

pub(crate) struct PreparedStamp {
    pub(crate) world: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) glyph_floor: u64,
    pub(crate) token: u64,
    pub(crate) cursor: worldrunner_world_simulation::FeedCursor,
    pub(crate) header: DisunityPresentation,
    /// The prepared frame's inputs the world feed does not record, as they were after extraction.
    pub(crate) unfed: worldrunner_world_simulation::UnfedInputs,
    /// A callback or a clock-dependent pose can leave this frame stale without a feed row.
    pub(crate) transient: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityQuad {
    pub texture: u64,
    pub textured: u32,
    pub overlay: u32,
    pub lighting: u32,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    pub p0_x: f32,
    pub p0_y: f32,
    pub p0_z: f32,
    pub p1_x: f32,
    pub p1_y: f32,
    pub p1_z: f32,
    pub p2_x: f32,
    pub p2_y: f32,
    pub p2_z: f32,
    pub p3_x: f32,
    pub p3_y: f32,
    pub p3_z: f32,
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityCoverage {
    pub identity: u64,
    pub width: u32,
    pub height: u32,
    pub length: u32,
}

/// Extracts one immutable frame from the loaded world's own layout and FontBook.
/// The next prepare or world unload releases the preceding frame.
/// # Safety
/// Output is writable for one presentation header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_presentation_prepare(
    world: u64,
    width: u32,
    height: u32,
    next_texture: u64,
    output: *mut DisunityPresentation,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let header = extract_prepared(s, width, height, next_texture, None)?;
        s.prepared_stamp = None;
        // SAFETY: `output` is writable for one record under the caller contract; its null check guards entry.
        unsafe { *output = header };
        Ok(())
    })
}

static NEXT_PREPARED_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn extract_prepared(
    s: &mut crate::store::Session,
    width: u32,
    height: u32,
    glyph_floor: u64,
    mut profile: Option<&mut PrepareProfile>,
) -> Result<DisunityPresentation, crate::errors::AbiError> {
    use worldrunner_world_simulation::presentation::frame::{
        FrameTimings, PresentationFrame, extract_frame_timed,
    };
    #[cfg(test)]
    {
        s.full_extractions += 1;
    }
    let mut timings = profile.is_some().then(FrameTimings::default);
    let PresentationFrame {
        mut plan,
        ui,
        mesh_objects,
        lights,
        render_shadows,
    } = extract_frame_timed(&mut s.native, &s.fonts, [width, height], timings.as_mut())
        .map_err(crate::errors::AbiError::from)?;
    if let Some((profile, timings)) = profile.as_deref_mut().zip(timings) {
        profile.add_extraction(timings, &s.objects);
    }
    let compose = profile.as_mut().map(|p| &mut p.record.compose_ns);
    let world_plan = plan.clone();
    timed_ns(compose, || compose_ui(&mut plan, &ui, glyph_floor))?;
    let header = presentation_header(&plan, mesh_objects.len(), [width, height])?;
    s.world_plan = Some(world_plan);
    s.presentation = Some(plan);
    s.ui_presentation = Some(ui.presentation.clone());
    s.mesh_objects = mesh_objects;
    s.lights = lights;
    s.render_shadows = render_shadows;
    Ok(header)
}

/// Appends the UI to a world picture. Non-overlay UI quads sort among the world quads, so the
/// result cannot be split back into a world part and a UI part.
pub(crate) fn compose_ui(
    plan: &mut worldrunner_world_simulation::presentation::extraction::WorldRenderPlan,
    ui: &worldrunner_world_simulation::ui::PreparedUi,
    glyph_floor: u64,
) -> Result<(), crate::errors::AbiError> {
    use worldrunner_world_simulation::{
        presentation::extraction::append_ui_from, ui::append_graphics,
    };
    append_graphics(plan, &ui.graphics)
        .map_err(|e| crate::errors::AbiError::from(e.to_string()))?;
    let glyph_start =
        next_glyph_texture(&plan.quads, glyph_floor).ok_or("texture identity exhausted")?;
    append_ui_from(plan, &ui.plan, glyph_start)
        .map_err(|e| crate::errors::AbiError::from(e.to_string()))?;
    Ok(())
}

/// Replaces only the UI of the stored frame: the UI is composed again over the world plan the
/// last full extraction stored, which is a copy of the world quads and far cheaper than
/// extracting them. Meshes, lights and the shadow switch stay as that extraction left them.
fn rebuild_ui(
    s: &mut crate::store::Session,
    width: u32,
    height: u32,
    glyph_floor: u64,
    mut profile: Option<&mut PrepareProfile>,
) -> Result<DisunityPresentation, crate::errors::AbiError> {
    use worldrunner_world_simulation::presentation::frame::{FrameTimings, extract_ui_frame_timed};
    let mut timings = profile.is_some().then(FrameTimings::default);
    let ui = extract_ui_frame_timed(&mut s.native, &s.fonts, [width, height], timings.as_mut())
        .map_err(crate::errors::AbiError::from)?;
    if let Some((profile, timings)) = profile.as_deref_mut().zip(timings) {
        profile.add_extraction(timings, &s.objects);
    }
    let mut plan = s.world_plan.clone().ok_or("no prepared frame to reuse")?;
    let compose = profile.as_mut().map(|p| &mut p.record.compose_ns);
    timed_ns(compose, || compose_ui(&mut plan, &ui, glyph_floor))?;
    let header = presentation_header(&plan, s.mesh_objects.len(), [width, height])?;
    s.presentation = Some(plan);
    s.ui_presentation = Some(ui.presentation.clone());
    Ok(header)
}
/// Returns the complete current frame when the supplied base cannot be reused.
/// # Safety
/// `request` and `output` are writable records.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_presentation_prepare_from_base(
    world: u64,
    request: *mut DisunityPrepareFromBase,
    output: *mut DisunityPresentation,
) -> DisunityResult {
    if request.is_null() || output.is_null() {
        return DisunityResult::invalid_argument();
    }
    // SAFETY: `request` is non-null and readable for one record by the caller contract and preceding null check.
    let mut input = unsafe { *request };
    let mut header = DisunityPresentation::default();
    match prepare_with_mesh_reuse(world, &mut input, &mut header) {
        Ok(_) => {
            // SAFETY: `output` and `request` are non-null and writable for one record by the caller contract and preceding checks.
            unsafe {
                output.write(header);
                request.write(input);
            }
            DisunityResult::ok()
        }
        Err(error) => error,
    }
}

/// Prepares the frame and reports whether the previous frame's mesh data was reused.
pub fn prepare_with_mesh_reuse(
    world: u64,
    request: &mut DisunityPrepareFromBase,
    output: &mut DisunityPresentation,
) -> Result<bool, DisunityResult> {
    if request.revision != 1 {
        return Err(DisunityResult::invalid_argument());
    }
    let result = {
        let mut store = crate::lock_store();
        prepare_from_base(&mut store, world, request, output)
    };
    result.map_err(|error| crate::abi::translate_error(Some(world), &error))
}
fn next_token() -> Result<u64, crate::errors::AbiError> {
    Ok(NEXT_PREPARED_TOKEN
        .fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |token| token.checked_add(1),
        )
        .map_err(|_| "prepared token exhausted")?)
}

fn prepare_from_base(
    store: &mut crate::store::Store,
    world: u64,
    request: &mut DisunityPrepareFromBase,
    output: &mut DisunityPresentation,
) -> Result<bool, crate::errors::AbiError> {
    let Decided {
        prepare,
        in_flight,
        mut profile,
    } = decide(store.session(world)?, world, request);
    let (status, ui_only) = match prepare {
        Prepare::Same(header) => {
            #[cfg(test)]
            reuse_safety_tests::verify_matches_fresh_extraction(
                store.session_mut(world)?,
                request,
                &header,
            )?;
            store.session_mut(world)?.prepare_profile =
                profile.map(|record| record.decided(profiling::SAME));
            request.status = 1;
            *output = header;
            return Ok(true);
        }
        Prepare::UiOnly => (2, true),
        Prepare::Full { changed } => (if changed { 2 } else { 0 }, false),
    };
    let next = next_token()?;
    let session = store.session_mut(world)?;
    let (width, height, floor) = (
        request.viewport_width,
        request.viewport_height,
        request.glyph_floor,
    );
    let prepared = if ui_only {
        rebuild_ui(session, width, height, floor, profile.as_mut())
    } else {
        extract_prepared(session, width, height, floor, profile.as_mut())
    };
    let header = prepared.inspect_err(|_| {
        session.prepared_stamp = None;
        session.prepare_profile = None;
    })?;
    #[cfg(test)]
    if ui_only {
        reuse_safety_tests::verify_matches_fresh_extraction(session, request, &header)?;
    }
    let decision = if ui_only { profiling::UI_ONLY } else { status };
    session.prepare_profile = profile.map(|record| record.decided(decision));
    commit_prepared(session, world, request, next, header, in_flight);
    request.status = status;
    *output = header;
    Ok(ui_only)
}
fn commit_prepared(
    session: &mut crate::store::Session,
    world: u64,
    request: &mut DisunityPrepareFromBase,
    token: u64,
    header: DisunityPresentation,
    in_flight: bool,
) {
    session.prepared_stamp = Some(PreparedStamp {
        world,
        width: request.viewport_width,
        height: request.viewport_height,
        glyph_floor: request.glyph_floor,
        token,
        cursor: session.native.feed_cursor(),
        header,
        unfed: session.native.unfed_presentation_inputs(),
        transient: in_flight || session.native.presentation_interpolates(),
    });
    request.token = token;
}

/// The header of a prepared frame: its size, counts, clear colour and presented camera.
fn presentation_header(
    plan: &worldrunner_world_simulation::presentation::extraction::WorldRenderPlan,
    mesh_objects: usize,
    [width, height]: [u32; 2],
) -> Result<DisunityPresentation, crate::errors::AbiError> {
    let mut header = DisunityPresentation {
        width,
        height,
        quads: u32::try_from(plan.quads.len()).map_err(|_| "quad count overflow")?,
        textures: u32::try_from(plan.textures.len()).map_err(|_| "texture count overflow")?,
        mesh_objects: u32::try_from(mesh_objects).map_err(|_| "mesh object count overflow")?,
        r: plan.clear[0],
        g: plan.clear[1],
        b: plan.clear[2],
        a: plan.clear[3],
        ..Default::default()
    };
    if let Some(state) = plan.camera_state {
        header.present = 1;
        write_header_camera(&mut header, &state);
    }
    Ok(header)
}

/// The identity glyph coverage textures start from: one past the highest identity a quad shows
/// below the player range, and at least `floor`. Player textures keep their own identities, so
/// a quad that shows one must not push glyph identities into the range the managed engine
/// allocates from.
fn next_glyph_texture(
    quads: &[worldrunner_world_simulation::presentation::extraction::SpriteQuad],
    floor: u64,
) -> Option<u64> {
    quads
        .iter()
        .filter_map(|q| q.texture)
        .filter(|id| *id < crate::textures::FIRST_PLAYER_TEXTURE)
        .max()
        .map_or(Some(floor), |n| n.checked_add(1).map(|n| n.max(floor)))
}

/// Writes a presented camera's pose and lens into a header that carries no counts.
pub(crate) fn write_header_camera(
    header: &mut DisunityPresentation,
    state: &worldrunner_camera::CameraState,
) {
    [header.eye_x, header.eye_y, header.eye_z] = state.pose.eye_meters.to_array();
    [header.forward_x, header.forward_y, header.forward_z] = state.pose.forward.to_array();
    [header.up_x, header.up_y, header.up_z] = state.pose.up.to_array();
    write_lens(header, state.lens);
}

fn write_lens(header: &mut DisunityPresentation, lens: worldrunner_camera::CameraLens) {
    use worldrunner_camera::CameraLens;
    match lens {
        CameraLens::Orthographic {
            half_height_meters,
            near_meters,
            far_meters,
        } => {
            header.lens = 0;
            header.half_height = half_height_meters;
            header.near = near_meters;
            header.far = far_meters;
        }
        CameraLens::Perspective {
            vertical_fov_radians,
            near_meters,
            far_meters,
        } => {
            header.lens = 1;
            header.vertical_fov = vertical_fov_radians;
            header.near = near_meters;
            header.far = far_meters;
        }
    }
}
/// # Safety
/// Output is writable for one quad. Index addresses the last prepared frame.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_presentation_quad(
    world: u64,
    index: u32,
    output: *mut DisunityQuad,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    read(world, |s| {
        let q = s
            .presentation
            .as_ref()
            .and_then(|p| p.quads.get(index as usize))
            .ok_or("presentation quad index out of range")?;
        let value = DisunityQuad {
            texture: q.texture.unwrap_or(0),
            textured: u32::from(q.texture.is_some()),
            overlay: u32::from(q.overlay),
            lighting: q.lighting as u32,
            sorting_layer: q.sorting_layer,
            sorting_order: q.sorting_order,
            p0_x: q.corners[0][0],
            p0_y: q.corners[0][1],
            p0_z: q.corners[0][2],
            p1_x: q.corners[1][0],
            p1_y: q.corners[1][1],
            p1_z: q.corners[1][2],
            p2_x: q.corners[2][0],
            p2_y: q.corners[2][1],
            p2_z: q.corners[2][2],
            p3_x: q.corners[3][0],
            p3_y: q.corners[3][1],
            p3_z: q.corners[3][2],
            u0: q.uv_rect[0],
            v0: q.uv_rect[1],
            u1: q.uv_rect[2],
            v1: q.uv_rect[3],
            r: q.color[0],
            g: q.color[1],
            b: q.color[2],
            a: q.color[3],
        };
        // SAFETY: `output` is writable for one record under the caller contract; its null check guards entry.
        unsafe {
            *output = value;
        }
        Ok(())
    })
}
/// # Safety
/// Metadata is writable; bytes is writable for capacity, or null when capacity is zero.
/// A zero-capacity query reports the exact required byte length without copying.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_presentation_coverage(
    world: u64,
    index: u32,
    output: *mut DisunityCoverage,
    bytes: *mut u8,
    capacity: u32,
) -> DisunityResult {
    if output.is_null() || (capacity != 0 && bytes.is_null()) {
        return DisunityResult::invalid_argument();
    }
    read(world, |s| {
        let (identity, texture) = s
            .presentation
            .as_ref()
            .and_then(|p| p.textures.iter().nth(index as usize))
            .ok_or("presentation texture index out of range")?;
        // SAFETY: The caller guarantees `output` is writable for one record and `bytes` for `capacity` bytes.
        unsafe { copy_coverage(*identity, texture, output, bytes, capacity) }
    })
}

/// # Safety
/// `output` is writable for one coverage record; `bytes` is writable for `capacity` bytes when
/// capacity is nonzero. `bytes` may be null when capacity is zero.
pub(crate) unsafe fn copy_coverage(
    identity: u64,
    texture: &worldrunner_world_simulation::presentation::CoverageTexture,
    output: *mut DisunityCoverage,
    bytes: *mut u8,
    capacity: u32,
) -> Result<(), crate::errors::AbiError> {
    let length = u32::try_from(texture.bytes.len()).map_err(|_| "coverage length overflow")?;
    // SAFETY: The caller contract requires `output` valid for one record; the public wrapper validates it.
    unsafe {
        *output = DisunityCoverage {
            identity,
            width: texture.width,
            height: texture.height,
            length,
        };
    }
    if capacity == 0 {
        return Ok(());
    }
    if capacity < length {
        return Err("coverage copy capacity is too small".into());
    }
    // SAFETY: The caller guarantees `bytes` is writable for `capacity` bytes, and the check above keeps
    // `length` within that.
    unsafe {
        std::ptr::copy_nonoverlapping(texture.bytes.as_ptr(), bytes, texture.bytes.len());
    }
    Ok(())
}

/// One mesh renderer of the last prepared frame. `mesh` is the renderer identity of the mesh
/// contents (see `disunity_mesh_read`), `object` the object's identity, and `slot_count` the
/// number of records `disunity_presentation_mesh_object` copies out.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityMeshObject {
    pub object: u64,
    pub mesh: u64,
    pub slot_count: u32,
}

/// Copies out mesh object `index` of the last prepared frame: the record, its matrix from mesh
/// coordinates to the frame's view basis, and its slots when `capacity` is nonzero (a capacity
/// below `slot_count` is rejected).
///
/// # Safety
/// `output` and `matrix` are writable for one record; `slots` is writable for `capacity` records,
/// or null when `capacity` is zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_presentation_mesh_object(
    world: u64,
    index: u32,
    output: *mut DisunityMeshObject,
    matrix: *mut DisunityMatrix,
    slots: *mut crate::mesh_renderer::DisunityDrawnMaterial,
    capacity: u32,
) -> DisunityResult {
    if output.is_null() || matrix.is_null() || (capacity != 0 && slots.is_null()) {
        return DisunityResult::invalid_argument();
    }
    read(world, |s| {
        let found = s
            .mesh_objects
            .get(index as usize)
            .ok_or("presentation mesh object index out of range")?;
        let slot_count =
            u32::try_from(found.slots.len()).map_err(|_| "mesh object slot count overflow")?;
        if capacity != 0 && capacity < slot_count {
            return Err("mesh object slot capacity is too small".into());
        }
        // SAFETY: `output` is writable for one record under the caller contract; its null check guards entry.
        unsafe {
            *output = DisunityMeshObject {
                object: s.objects.id_of(found.object).unwrap_or(0),
                mesh: found.mesh,
                slot_count,
            };
            *matrix = DisunityMatrix::from(found.local_to_world);
            if capacity != 0 {
                for (position, slot) in found.slots.iter().enumerate() {
                    let [r, g, b, a] = slot.color;
                    let texture = slot.texture;
                    slots
                        .add(position)
                        .write(crate::mesh_renderer::DisunityDrawnMaterial {
                            r,
                            g,
                            b,
                            a,
                            texture,
                        });
                }
            }
        }
        Ok(())
    })
}

/// The color and texture drawn by one material slot.
pub use worldrunner_world_simulation::DrawnMaterial as MeshSlot;

/// One mesh renderer the last prepared frame shows.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshObjectView {
    pub object: u64,
    /// The renderer identity of the mesh contents, the one `disunity_mesh_read` takes.
    pub mesh: u64,
    /// Column-major matrix from the mesh's own coordinates to the frame's view basis.
    pub local_to_world: [f32; 16],
    /// The row's own slot storage, shared with the prepared frame, so a read copies no slots.
    pub slots: std::sync::Arc<[MeshSlot]>,
}

/// The first `count` mesh renderers of the last prepared frame, in the frame's order, copied out
/// under one session read. `count` of zero returns no rows without reading the session.
pub fn prepared_mesh_objects(
    world: u64,
    count: u32,
) -> Result<Vec<MeshObjectView>, DisunityResult> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut views = Vec::new();
    let status = read(world, |s| {
        let rows = s
            .mesh_objects
            .get(..count as usize)
            .ok_or("presentation mesh object index out of range")?;
        views.reserve(rows.len());
        for found in rows {
            u32::try_from(found.slots.len()).map_err(|_| "mesh object slot count overflow")?;
            views.push(MeshObjectView {
                object: s.objects.id_of(found.object).unwrap_or(0),
                mesh: found.mesh,
                local_to_world: found.local_to_world,
                slots: found.slots.clone(),
            });
        }
        Ok(())
    });
    if status.code == 0 {
        Ok(views)
    } else {
        Err(status)
    }
}

#[cfg(test)]
#[path = "presentation_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "presentation_ui_reuse_tests.rs"]
mod ui_reuse_tests;

#[cfg(test)]
#[path = "presentation_interpolation_tests.rs"]
mod interpolation_tests;

#[cfg(test)]
#[path = "presentation_profile_tests.rs"]
mod profile_tests;

#[cfg(test)]
#[path = "presentation_reuse_safety_tests.rs"]
mod reuse_safety_tests;

impl From<[f32; 16]> for DisunityMatrix {
    fn from(matrix: [f32; 16]) -> Self {
        Self {
            m0: matrix[0],
            m1: matrix[1],
            m2: matrix[2],
            m3: matrix[3],
            m4: matrix[4],
            m5: matrix[5],
            m6: matrix[6],
            m7: matrix[7],
            m8: matrix[8],
            m9: matrix[9],
            m10: matrix[10],
            m11: matrix[11],
            m12: matrix[12],
            m13: matrix[13],
            m14: matrix[14],
            m15: matrix[15],
        }
    }
}
