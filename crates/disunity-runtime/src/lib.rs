//! The CoreCLR host for Disunity: boots a configured .NET runtime, loads the
//! managed assemblies through hostfxr, and drives the engine image of the
//! process for both sides of the boundary.
//!
//! The single-image rule is structural: this crate links the
//! `worldrunner-disunity-ffi` rlib and calls its functions directly, and the
//! executable that links this crate exports those functions dynamically. The
//! managed side binds its `DllImport`s to the executable itself
//! (`NativeLibrary.GetMainProgramHandle`), so C# and Rust observe one object
//! table in one image. An executable that boots a host needs the link argument
//! for dynamic export; see the `build.rs` of `play` and of this crate.

mod file_reads;
mod file_reads_bridge;
#[cfg(test)]
mod file_reads_tests;
mod hostfxr_path;
#[cfg(test)]
mod textures_tests;

use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

mod gpu_assets;
mod gpu_flush;
mod gpu_reads;
mod graphics_snapshot;
mod managed_entrypoints;
pub mod monotonic;
pub mod signal_stack;
mod update_profile;

use managed_entrypoints::ManagedBridge;

pub use gpu_flush::{GpuFlush, GpuFlushHandler};
pub use gpu_reads::{GpuComputeBuffer, GpuComputeShader, GpuKernel, GpuScope, GpuShader};
pub use monotonic::KernelMonotonic;
pub use native::DisunityErrorReason;
pub use native::DisunityObjectState;
use worldrunner_disunity_ffi as ffi;
/// The ABI's records and error reasons: the types of the engine image this process runs.
pub use worldrunner_disunity_ffi::records as native;

use native::{DisunityAdvance, DisunityResult};

/// The stored assets available to an offscreen frame, whether read between frames or during a
/// managed GPU flush.
pub trait StoredAssetReader {
    /// The channels stored under mesh `identity`, or `None` when the managed engine stored none or
    /// when the stored generation is still `known_generation`, so an unchanged mesh costs no copy.
    /// A stored generation is at least 1, so a `known_generation` of 0 always gets the channels.
    fn mesh_channels_since(
        &self,
        identity: u64,
        known_generation: u64,
    ) -> Result<Option<MeshChannels>, HostError>;

    /// The texture stored under renderer `identity`, or `None` when the managed engine stored no
    /// such texture or its generation is still `known_generation`, so an unchanged texture costs no
    /// byte copy.
    fn player_texture(
        &self,
        identity: u64,
        known_generation: u64,
    ) -> Result<Option<PlayerTexture>, HostError>;

    /// The sampler of the texture stored under renderer `identity`, or `None` when the managed
    /// engine stored no such texture. Compare `generation` with the one held to see a change.
    fn texture_sampler(&self, identity: u64) -> Result<Option<TextureSampler>, HostError>;
}

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("the running executable, which is the engine image, cannot be resolved: {0}")]
    EngineImage(String),
    #[error("managed assembly or runtime configuration not found: {0}")]
    ManagedArtifactsMissing(PathBuf),
    #[error("a managed host is already active in this process")]
    AlreadyBooted,
    #[error("a world is already loaded")]
    WorldAlreadyLoaded,
    #[error("hostfxr failed to load a .NET runtime: {0}")]
    Hostfxr(String),
    #[error("managed slice run failed with code {code}: {message}")]
    SliceRun { code: i32, message: String },
    #[error("disunity abi call failed with code {0}")]
    Abi(i32),
    #[error("native operation failed ({code}/{reason:?}): {message}")]
    Native {
        code: i32,
        reason: DisunityErrorReason,
        message: String,
    },
    #[error(
        "texture {identity} is stored with dimension code {dimension}, which this host does not know"
    )]
    TextureShape { identity: u64, dimension: u32 },
    #[error("managed callback failed: {0}")]
    Managed(String),
    #[error("native file reader startup failed: {0}")]
    FileReads(#[source] std::io::Error),
    #[error("no slice world is loaded")]
    NoWorld,
}

static CLAIMED: AtomicBool = AtomicBool::new(false);

struct HostClaim;

impl HostClaim {
    fn acquire() -> Result<Self, HostError> {
        CLAIMED
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| HostError::AlreadyBooted)?;
        Ok(Self)
    }
}

impl Drop for HostClaim {
    fn drop(&mut self) {
        CLAIMED.store(false, Ordering::SeqCst);
    }
}

/// Explicit application boundary. The bridge must expose the unmanaged `Run`,
/// `WorldHandle`, `Unload`, `Dispatch`, `Error`, `ReadPosition`,
/// `ConfigureNativeLibrary`, `TokenAlloc`, `TokenFree`, and `TokenLive` methods. It may also expose
/// `RenderFrame`, `SetScreen`, the update timings and `MainProgramExport`, which
/// [`DisunityHost::main_program_exports`] asks.
/// `Run` receives a UTF-8 fixture path; no application assembly is selected implicitly.
#[derive(Clone, Debug)]
pub struct ManagedHostConfig {
    pub runtime_config: PathBuf,
    pub assembly: PathBuf,
    pub bridge_type: String,
}

impl ManagedHostConfig {
    fn validate(&self) -> Result<(), HostError> {
        for path in [&self.runtime_config, &self.assembly] {
            if !path.is_file() {
                return Err(HostError::ManagedArtifactsMissing(path.clone()));
            }
        }
        if self.bridge_type.trim().is_empty() {
            return Err(HostError::Hostfxr(
                "bridge type must be explicit and nonempty".into(),
            ));
        }
        Ok(())
    }
}

/// One booted host. One CLR exists per process, so hosts create exactly one
/// and run any number of slice lifecycles through it.
pub struct DisunityHost {
    boot_times: [std::time::Duration; 2],
    first_dispatch: Option<std::time::Duration>,
    measure_dispatch: bool,
    bridge: ManagedBridge,
    file_reads: Option<file_reads_bridge::FileReadBridge>,
    /// The world of the in-flight slice run; cleared by [`DisunityHost::unload_slice`].
    world: Option<u64>,
    /// How many mesh renderers the last prepared frame showed.
    last_mesh_objects: u32,
    /// The GPU flush handler the engine image holds a pointer to, or null.
    gpu_flush: *mut gpu_flush::FlushContext,
    /// GCHandle pinned for the in-flight run; freed on unload. Kept
    /// engine-side so a leak is observable here, not only in managed memory.
    live_token: Option<isize>,
    _claim: HostClaim,
    _thread_affinity: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl DisunityHost {
    /// Boots .NET from the slice assembly's runtimeconfig on this executable's engine image, and
    /// binds the slice's `[UnmanagedCallersOnly]` entries.
    ///
    /// The configuration must identify trusted native and managed code.
    /// Only one host may own the process-wide managed bridge at a time.
    pub fn boot(config: &ManagedHostConfig) -> Result<Self, HostError> {
        config.validate()?;
        signal_stack::release_small_signal_stack();
        let claim = HostClaim::acquire()?;
        // The managed side binds its imports to this executable's exports, which exist only when
        // the linker kept the whole ABI; referencing the pin table is what keeps it.
        std::hint::black_box(ffi::pinned_export_count());
        let start = std::time::Instant::now();
        let (bridge, hostfxr) = ManagedBridge::load(config)?;
        bridge.configure()?;
        let boot_times = [hostfxr, start.elapsed().saturating_sub(hostfxr)];
        let file_reads = file_reads_bridge::FileReadBridge::attach(config)?;

        Ok(Self {
            boot_times,
            first_dispatch: None,
            measure_dispatch: true,
            bridge,
            file_reads: Some(file_reads),
            world: None,
            last_mesh_objects: 0,
            gpu_flush: std::ptr::null_mut(),
            live_token: None,
            _claim: claim,
            _thread_affinity: std::marker::PhantomData,
        })
    }

    /// Wall durations for hostfxr initialization and managed bridge binding/configuration.
    pub fn boot_times(&self) -> [std::time::Duration; 2] {
        self.boot_times
    }

    /// Wall duration of the first scheduler/managed callback batch, before rendering.
    pub fn first_dispatch_time(&self) -> Option<std::time::Duration> {
        self.first_dispatch
    }

    /// The ABI handle of the world of the in-flight slice run, or `None` when no slice is loaded.
    #[must_use]
    pub fn world_handle(&self) -> Option<u64> {
        self.world
    }

    /// Loads a world and builds the slice from `fixture`; the world stays
    /// live for [`DisunityHost::export_objects`] until
    /// [`DisunityHost::unload_slice`].
    pub fn run_slice(&mut self, fixture: &Path) -> Result<(), HostError> {
        if self.world.is_some() {
            return Err(HostError::WorldAlreadyLoaded);
        }
        let fixture = CString::new(fixture.to_string_lossy().as_bytes()).map_err(|_| {
            HostError::SliceRun {
                code: -1,
                message: "the slice path contains a NUL byte".into(),
            }
        })?;
        // SAFETY: the loaded managed bridge exposes a scalar token allocator with no pointers.
        let token = unsafe { (self.bridge.token_alloc)() };
        self.live_token = Some(token);
        // SAFETY: fixture owns its nul-terminated path until run_slice returns.
        let code = unsafe { (self.bridge.run_slice)(fixture.as_ptr()) };
        if code != 0 {
            // Read the failure before unloading, which may replace it.
            let message = self.bridge.failure();
            // SAFETY: the loaded bridge unload entry point takes no pointers.
            unsafe { (self.bridge.unload)() };
            // SAFETY: token was allocated by this bridge and has not been freed.
            // SAFETY: token was allocated by this bridge and is freed once after unload.
            unsafe { (self.bridge.token_free)(token) };
            self.live_token = None;
            return Err(HostError::SliceRun { code, message });
        }
        // SAFETY: the loaded bridge returns a scalar handle for the world just loaded.
        self.world = Some(unsafe { (self.bridge.world_handle)() });
        self.last_mesh_objects = 0;
        self.first_dispatch = None;
        self.measure_dispatch = true;
        Ok(())
    }

    /// Asks the managed side to render the frame the world just advanced. The managed host calls
    /// the current render pipeline, if it has one; a bridge without the export has nothing to
    /// render.
    fn render_frame(&self) -> Result<(), HostError> {
        let Some(render) = self.bridge.render_frame else {
            return Ok(());
        };
        // SAFETY: render is a bound, no-argument managed bridge function.
        if unsafe { render() } == 0 {
            Ok(())
        } else {
            Err(HostError::Managed(self.bridge.failure()))
        }
    }

    fn native_error(&self, result: DisunityResult) -> HostError {
        let Some(world) = self.world else {
            return HostError::NoWorld;
        };
        let mut owned = native::DisunityBuffer::default();
        // SAFETY: owned is writable for one descriptor and remains alive through the call.
        let taken = unsafe { ffi::buffers::disunity_error_take(world, &mut owned) };
        if taken.code != 0 {
            return HostError::Abi(taken.code);
        }
        let mut bytes = vec![0; owned.length as usize];
        let mut written = 0;
        // SAFETY: bytes owns owned.length output bytes; written is one local output word.
        let copied = unsafe {
            ffi::buffers::disunity_buffer_copy(
                owned.handle,
                bytes.as_mut_ptr(),
                owned.length,
                &mut written,
            )
        };
        let freed = ffi::buffers::disunity_buffer_free(owned.handle);
        if copied.code != 0 || freed.code != 0 || written != owned.length {
            return HostError::Abi(2);
        }
        HostError::Native {
            code: result.code,
            reason: decode_reason(result.detail),
            message: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    /// Mutates the very same native object used by managed wrappers.
    pub fn set_position(&mut self, object: u64, value: [f32; 3]) -> Result<(), HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        // SAFETY: the transform setter receives only scalar values and a live world handle.
        let result = unsafe {
            ffi::abi::disunity_transform_set_position(world, object, value[0], value[1], value[2])
        };
        if result.code == 0 {
            Ok(())
        } else {
            Err(self.native_error(result))
        }
    }

    pub fn managed_position(&self, object: u64) -> Result<[f32; 3], HostError> {
        self.world.ok_or(HostError::NoWorld)?;
        let mut value = [0.0; 3];
        // SAFETY: value is writable for three floats through this synchronous bridge call.
        let code = unsafe { (self.bridge.read_position)(object, value.as_mut_ptr()) };
        if code == 0 {
            Ok(value)
        } else {
            Err(HostError::Managed(self.bridge.failure()))
        }
    }

    /// Bulk-extracts live object states; the renderer's per-frame read.
    pub fn export_objects(&self) -> Result<Vec<DisunityObjectState>, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let mut written = 0_u32;
        // SAFETY: capacity-probe call with a null buffer; written is a valid out-ptr.
        // SAFETY: null states with zero capacity is a probe; filled is one writable local word.
        // SAFETY: states owns written writable rows; filled is one writable local output. The ABI
        // bounds writes to capacity even if the world changes after the probe.
        let code = unsafe {
            ffi::abi::disunity_world_export_objects(world, std::ptr::null_mut(), 0, &mut written)
        };
        if code.code != 0 {
            return Err(HostError::Abi(code.code));
        }
        let mut states = vec![
            DisunityObjectState {
                object: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                rotation_y_radians: 0.0,
                material_slot: 0,
            };
            written as usize
        ];
        let mut filled = 0_u32;
        // SAFETY: states has `written` rows; filled is a valid out-ptr.
        let code = unsafe {
            ffi::abi::disunity_world_export_objects(
                world,
                states.as_mut_ptr(),
                written,
                &mut filled,
            )
        };
        if code.code != 0 || filled != written {
            return Err(HostError::Abi(code.code));
        }
        Ok(states)
    }

    /// Ends the slice: unloads the managed world and frees the run's token.
    pub fn unload_slice(&mut self) -> Result<(), HostError> {
        let token = self.live_token.ok_or(HostError::NoWorld)?;
        if let Some(world) = self.world {
            self.detach_gpu_flush(world);
        }
        // SAFETY: the loaded managed bridge unload entry point takes no pointers.
        let code = unsafe { (self.bridge.unload)() };
        unsafe { (self.bridge.token_free)(token) };
        self.world = None;
        self.live_token = None;
        if code == 0 {
            Ok(())
        } else {
            Err(HostError::Managed(self.bridge.failure()))
        }
    }

    /// Live and allocated world-slot counts, the soak drain check.
    pub fn store_statistics(&self) -> (u64, u64) {
        let (live, allocated) = ffi::store_statistics();
        (live as u64, allocated as u64)
    }

    /// Managed-side live token count, a genuine Rust-to-C# read.
    pub fn token_live(&self) -> i32 {
        // SAFETY: the loaded bridge exposes a scalar token count with no pointers.
        unsafe { (self.bridge.token_live)() }
    }

    /// Engine-side token state; the soak asserts it drains to unheld.
    pub fn engine_token_live(&self) -> bool {
        self.live_token.is_some()
    }
}

impl Drop for DisunityHost {
    fn drop(&mut self) {
        if self.live_token.is_some() {
            let _ = self.unload_slice();
        }
        self.file_reads = None;
        self.free_gpu_flush();
    }
}

fn decode_reason(reason: u64) -> DisunityErrorReason {
    use DisunityErrorReason as R;
    match reason {
        2 => R::InvalidTime,
        3 => R::WrongCallback,
        4 => R::CallbackFailed,
        5 => R::Faulted,
        6 => R::AbortedScope,
        7 => R::Capacity,
        8 => R::SingularParent,
        9 => R::Physics,
        10 => R::StaleHandle,
        11 => R::AdvanceInProgress,
        12 => R::InvalidComponent,
        13 => R::Ui,
        14 => R::NotReady,
        _ => R::InvalidArgument,
    }
}

mod sprites;

mod input;
mod main_program;
mod mesh_channels;
mod meshes;
mod presentation;
mod presentation_camera;
mod presentation_lights;
mod presentation_ui;
mod textures;

pub use mesh_channels::{MeshChannel, MeshChannels, MeshRange};
pub use meshes::{MeshObjectView, MeshRun, MeshSlot, PlayerMesh};
pub use presentation::{
    PrepareProfile, PreparedPresentation, PresentationBase, PresentationExport,
};
pub use presentation_lights::PresentationLight;
pub use textures::{PlayerTexture, TextureDimension, TextureSampler};
