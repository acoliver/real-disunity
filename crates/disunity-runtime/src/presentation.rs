//! Complete prepared observations from the same loaded engine image as C#.
mod base;
mod profile;

use crate::{DisunityHost, HostError, gpu_flush::symbol, native};
use base::finish_export;
pub use base::{PreparedPresentation, PresentationBase, PresentationExport};
pub use profile::PrepareProfile;
use worldrunner_camera::{
    CameraLens, CameraPose, CameraState, ViewConvention, ViewHandedness, Viewport, resolve,
};
use worldrunner_world_simulation::presentation::{
    CoverageTexture as SceneTexture,
    extraction::{SpriteQuad, WorldRenderPlan},
};

pub(crate) type Prepare = unsafe extern "C" fn(
    u64,
    u32,
    u32,
    u64,
    *mut native::DisunityPresentation,
) -> native::DisunityResult;

pub(crate) type PrepareFromBase = unsafe extern "C" fn(
    u64,
    *mut native::DisunityPrepareFromBase,
    *mut native::DisunityPresentation,
) -> native::DisunityResult;

pub(crate) type PrepareProfileCall =
    unsafe extern "C" fn(u64, *mut native::DisunityPrepareProfile) -> native::DisunityResult;

pub(crate) type QuadRead =
    unsafe extern "C" fn(u64, u32, *mut native::DisunityQuad) -> native::DisunityResult;

pub(crate) fn prepare_frame(
    prepare: Prepare,
    world: u64,
    [width, height]: [u32; 2],
    next_texture: u64,
    check: impl Fn(native::DisunityResult) -> Result<(), HostError>,
) -> Result<native::DisunityPresentation, HostError> {
    let mut header = native::DisunityPresentation::default();
    check(unsafe { prepare(world, width, height, next_texture, &mut header) })?;
    Ok(header)
}

impl DisunityHost {
    /// Extracts sprites, tiles, camera and native-layout glyph coverage in one frame.
    pub fn export_presentation(
        &mut self,
        viewport: [u32; 2],
        next_texture: u64,
    ) -> Result<WorldRenderPlan, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let prepare: Prepare = symbol(&self._library, b"disunity_presentation_prepare\0")?;
        let header = prepare_frame(prepare, world, viewport, next_texture, |r| self.check(r))?;
        self.last_mesh_objects = header.mesh_objects;
        self.read_plan(world, header)
    }

    /// Prepares one frame against the caller's retained [`PresentationBase`] and copies it out:
    /// [`DisunityHost::prepare_presentation_from_base`] and then
    /// [`DisunityHost::read_prepared_presentation`].
    pub fn export_presentation_from_base(
        &mut self,
        viewport: [u32; 2],
        glyph_floor: u64,
        base: Option<&PresentationBase>,
    ) -> Result<PresentationExport, HostError> {
        let prepared = self.prepare_presentation_from_base(viewport, glyph_floor, base)?;
        self.read_prepared_presentation(prepared, base)
    }

    /// The first half of an export: the native image answers Full, Changed or Same for the
    /// caller's retained base and, for Full and Changed, prepares the frame without copying a row.
    pub fn prepare_presentation_from_base(
        &mut self,
        viewport: [u32; 2],
        glyph_floor: u64,
        base: Option<&PresentationBase>,
    ) -> Result<PreparedPresentation, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let (request, header) = self.request_from_base(world, viewport, glyph_floor, base)?;
        Ok(PreparedPresentation {
            scope: base::ExportScope {
                world,
                viewport,
                glyph_floor,
            },
            native: base::NativePrepared {
                status: request.status,
                token: request.token,
            },
            header,
        })
    }

    /// The second half of an export. Same reuses the base's plan `Arc` without reading a single
    /// native row; Changed and Full copy the authoritative frame exactly once and retain the
    /// native token. The host keeps no shadow cache; the caller alone retains the returned base
    /// once its viewer accepts the update. `base` is the one the prepare was asked against.
    pub fn read_prepared_presentation(
        &mut self,
        prepared: PreparedPresentation,
        base: Option<&PresentationBase>,
    ) -> Result<PresentationExport, HostError> {
        let PreparedPresentation {
            scope,
            native,
            header,
        } = prepared;
        let exported = finish_export(scope, native, base, || self.read_plan(scope.world, header))?;
        self.last_mesh_objects = header.mesh_objects;
        Ok(exported)
    }

    /// Asks the native image to prepare one frame against the caller's base and returns the
    /// filled request and the new frame header. All symbols and generated records belong to
    /// the image retained by this host.
    fn request_from_base(
        &self,
        world: u64,
        viewport: [u32; 2],
        glyph_floor: u64,
        base: Option<&PresentationBase>,
    ) -> Result<
        (
            native::DisunityPrepareFromBase,
            native::DisunityPresentation,
        ),
        HostError,
    > {
        let prepare: PrepareFromBase =
            symbol(&self._library, b"disunity_presentation_prepare_from_base\0")?;
        let mut request = native::DisunityPrepareFromBase {
            revision: base::BASE_REVISION,
            viewport_width: viewport[0],
            viewport_height: viewport[1],
            glyph_floor,
            token: base.map_or(0, PresentationBase::token),
            status: 0,
        };
        let mut header = native::DisunityPresentation::default();
        self.check(unsafe { prepare(world, &mut request, &mut header) })?;
        Ok((request, header))
    }

    /// The one decode the legacy and from-base paths share: camera from the header, then every
    /// quad and coverage row copied out of the prepared frame exactly once.
    fn read_plan(
        &self,
        world: u64,
        header: native::DisunityPresentation,
    ) -> Result<WorldRenderPlan, HostError> {
        let quad: QuadRead = symbol(&self._library, b"disunity_presentation_quad\0")?;
        let coverage: Coverage = symbol(&self._library, b"disunity_presentation_coverage\0")?;
        let state = (header.present == 1)
            .then(|| camera_state(header))
            .transpose()?;
        let camera = state
            .as_ref()
            .map(resolve)
            .transpose()
            .map_err(|e| HostError::Managed(e.to_string()))?;
        let mut plan = WorldRenderPlan {
            camera,
            camera_state: state,
            clear: [header.r, header.g, header.b, header.a],
            quads: vec![],
            textures: Default::default(),
        };
        for index in 0..header.quads {
            let mut q = native::DisunityQuad::default();
            self.check(unsafe { quad(world, index, &mut q) })?;
            plan.quads.push(decode_quad(q));
        }
        plan.textures = read_coverage(world, header.textures, coverage)
            .map_err(|failed| self.native_error(failed))?;
        Ok(plan)
    }

    /// Turns a failed result into the error with the world's own message, so a log says why.
    pub(crate) fn check(&self, result: native::DisunityResult) -> Result<(), HostError> {
        if result.code == 0 {
            Ok(())
        } else {
            Err(self.native_error(result))
        }
    }
}
fn camera_state(h: native::DisunityPresentation) -> Result<CameraState, HostError> {
    let lens = match h.lens {
        0 => CameraLens::Orthographic {
            half_height_meters: h.half_height,
            near_meters: h.near,
            far_meters: h.far,
        },
        1 => CameraLens::Perspective {
            vertical_fov_radians: h.vertical_fov,
            near_meters: h.near,
            far_meters: h.far,
        },
        other => {
            return Err(HostError::Managed(format!(
                "unknown camera lens kind {other}"
            )));
        }
    };
    Ok(CameraState {
        pose: CameraPose {
            eye_meters: glam::DVec3::new(h.eye_x, h.eye_y, h.eye_z),
            forward: glam::DVec3::new(h.forward_x, h.forward_y, h.forward_z),
            up: glam::DVec3::new(h.up_x, h.up_y, h.up_z),
        },
        lens,
        viewport: Viewport {
            width: h.width,
            height: h.height,
        },
        convention: ViewConvention {
            handedness: ViewHandedness::DirectXLeftHanded,
        },
    })
}
pub(crate) fn decode_quad(q: native::DisunityQuad) -> SpriteQuad {
    SpriteQuad {
        lighting: worldrunner_world_simulation::presentation::SpriteLighting::try_from(q.lighting)
            .expect("native quad material is validated"),
        overlay: q.overlay == 1,
        corners: [
            [q.p0_x, q.p0_y, q.p0_z],
            [q.p1_x, q.p1_y, q.p1_z],
            [q.p2_x, q.p2_y, q.p2_z],
            [q.p3_x, q.p3_y, q.p3_z],
        ],
        uv_rect: [q.u0, q.v0, q.u1, q.v1],
        color: [q.r, q.g, q.b, q.a],
        texture: (q.textured == 1).then_some(q.texture),
        sorting_layer: q.sorting_layer,
        sorting_order: q.sorting_order,
    }
}

pub(crate) type Coverage = unsafe extern "C" fn(
    u64,
    u32,
    *mut native::DisunityCoverage,
    *mut u8,
    u32,
) -> native::DisunityResult;

pub(crate) fn read_coverage(
    world: u64,
    count: u32,
    coverage: Coverage,
) -> Result<std::collections::BTreeMap<u64, SceneTexture>, native::DisunityResult> {
    let ok = |result: native::DisunityResult| {
        if result.code == 0 {
            Ok(())
        } else {
            Err(result)
        }
    };
    let mut textures = std::collections::BTreeMap::new();
    for index in 0..count {
        let mut meta = native::DisunityCoverage::default();
        ok(unsafe { coverage(world, index, &mut meta, std::ptr::null_mut(), 0) })?;
        let mut bytes = vec![0; meta.length as usize];
        ok(unsafe { coverage(world, index, &mut meta, bytes.as_mut_ptr(), meta.length) })?;
        textures.insert(
            meta.identity,
            SceneTexture {
                width: meta.width,
                height: meta.height,
                bytes: bytes.into(),
            },
        );
    }
    Ok(textures)
}

#[cfg(test)]
#[path = "presentation/base_tests.rs"]
mod base_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn header(lens: u32) -> native::DisunityPresentation {
        native::DisunityPresentation {
            present: 1,
            width: 64,
            height: 32,
            lens,
            half_height: 8.,
            vertical_fov: 1.25,
            near: 0.5,
            far: 200.,
            forward_z: 1.,
            up_y: 1.,
            ..Default::default()
        }
    }

    #[test]
    fn lens_kind_zero_rebuilds_the_orthographic_lens() {
        let state = camera_state(header(0)).unwrap();
        assert_eq!(
            state.lens,
            CameraLens::Orthographic {
                half_height_meters: 8.,
                near_meters: 0.5,
                far_meters: 200.
            }
        );
        assert_eq!((state.viewport.width, state.viewport.height), (64, 32));
    }

    #[test]
    fn lens_kind_one_rebuilds_the_perspective_lens() {
        let state = camera_state(header(1)).unwrap();
        assert_eq!(
            state.lens,
            CameraLens::Perspective {
                vertical_fov_radians: 1.25,
                near_meters: 0.5,
                far_meters: 200.
            }
        );
        assert!(
            resolve(&state).is_ok(),
            "the rebuilt lens resolves to a view"
        );
    }

    #[test]
    fn an_unknown_lens_kind_is_an_error_naming_the_kind() {
        let failed = camera_state(header(2)).unwrap_err();
        assert!(
            matches!(&failed, HostError::Managed(m) if m.contains('2')),
            "{failed:?}"
        );
    }
}
