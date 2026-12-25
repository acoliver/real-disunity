//! The runtime: the caller's device and submission authority with the resources, modules and
//! pipelines built on them.

use std::borrow::Cow;
use std::collections::HashMap;
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::task::Context;
use std::task::Poll;
use std::task::Waker;

use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_gpu::configuration::AllocationSet;
use worldrunner_render_gpu::submission::Publications;
use worldrunner_render_gpu::submission::SubmissionAuthority;

use crate::budget::Ledger;
use crate::budget::Note;
use crate::budget::Reservation;
use crate::error::ProgramError;
use crate::module::StageProgram;
use crate::registry::Registry;
use crate::resources::Pins;
use crate::resources::Store;
use crate::stats::Counters;

pub use crate::arena::AdmittedPrograms;
pub use crate::arena::ProgramArena;
pub use crate::batch::GeometryDraw;
pub use crate::batch::PassCommands;
pub use crate::batch::PipelineDraw;
pub use crate::batch::PreparedPipeline;
pub use crate::batch::VertexBufferSpec;
pub use crate::batch::VertexLayoutSpec;
pub use crate::block_transfer::BlockDestination;
pub use crate::block_transfer::BlockImageTransfer;
pub use crate::block_transfer::BlockSource;
pub use crate::block_transfer::LentBlockDestination;
pub use crate::block_transfer::PreparedBlockTransfer;
pub use crate::budget::Holding;
pub use crate::create::TextureShape;
pub use crate::dispatch::DispatchRequest;
pub use crate::dispatch::ImportedDispatch;
pub use crate::dispatch::PreparedDispatch;
pub use crate::draw::DrawRequest;
pub use crate::draw::Geometry;
pub use crate::draw::VertexInput;
pub use crate::external_group::ExternalGroup;
pub use crate::external_hold::ExternalHold;
pub use crate::import::BorrowedGeometry;
pub use crate::import::Import;
pub use crate::import::ImportedDraw;
pub use crate::import::ImportedGeometry;
pub use crate::import::ImportedIndices;
pub use crate::import::ImportedResource;
pub use crate::import::ImportedTexture;
pub use crate::import::ImportedVertexInput;
pub use crate::import::whole_range;
pub use crate::material::MaterialDraw;
pub use crate::material::MaterialHandle;
pub use crate::material::MaterialPacket;
pub use crate::packet::DrawPacket;
pub use crate::packet::MAX_COLOR_ATTACHMENTS;
pub use crate::packet::PreparedProgramDraw;
pub use crate::packet::TargetSignature;
pub use crate::program::ComputeProgram;
pub use crate::program::ExternalSet;
pub use crate::program::GraphicsProgram;
pub use crate::readback::MappingTargetRead;
pub use crate::readback::PendingBufferRead;
pub use crate::readback::PendingTargetRead;
pub use crate::readback::TargetImage;
pub use crate::readback::TextureLevel;
pub use crate::record::{DrawOffsets, ProgramPass, RecordCounts};
pub use crate::registry::ProgramDesc;
pub use crate::registry::ProgramHandle;
pub use crate::registry::StageDesc;
pub use crate::registry::VariantDesc;
pub use crate::resources::BoundResource;
pub use crate::resources::BufferHandle;
pub use crate::resources::Keepalive;
pub use crate::resources::Resource;
pub use crate::resources::TargetHandle;
pub use crate::resources::TextureHandle;
pub use crate::set::ImportTable;
pub use crate::set::PreparedSet;
pub use crate::stats::RuntimeStats;

/// Shares the caller's wgpu device and `SubmissionAuthority`, owns the resources it creates by
/// handle, and caches shader modules and pipelines keyed by their content.
///
/// The runtime records into frames and never submits. A caller opens a frame with
/// `SubmissionAuthority::begin`, passes it to `draw`, `dispatch` and the readbacks, and
/// submits it. The runtime reaches the queue only to upload initial texture contents.
///
/// Every buffer, texture, render target, depth attachment and readback staging buffer is
/// admitted against the `AllocationBudget` given at construction before it is created. Pipelines,
/// shader modules, bind groups and the sampler are not counted: render-gpu's allocation sets
/// describe buffer, texture and readback storage only.
pub struct ProgramRuntime {
    pub(crate) phase_reporter: Option<PhaseReporter>,
    pub(crate) device: wgpu::Device,
    pub(crate) authority: SubmissionAuthority,
    pub(crate) store: Store,
    /// Registered programs and the materials made from them.
    pub(crate) registry: Registry,
    pub(crate) ledger: Ledger,
    /// The bytes the runtime may hold. It only goes down after construction, when the device
    /// fails an allocation the budget admitted.
    budget: AtomicU64,
    /// Whether the budget is the device's, shared with the viewer's census bytes, and not an
    /// allotment of its own. See [`count_viewer`](Self::count_viewer).
    viewer_counted: bool,
    /// Makes the next guarded allocation report the device out of memory.
    #[cfg(feature = "test-support")]
    fail_next: std::sync::atomic::AtomicBool,
    /// The one sampler every sampler binding gets: linear filtering, clamped to the edge.
    pub(crate) sampler: worldrunner_render_post::contracts::CheckedSampler,
    /// The sampler of a binding declared non-filtering: nearest texel and mip, clamped to the
    /// edge.
    pub(crate) non_filtering_sampler: worldrunner_render_post::contracts::CheckedSampler,
    modules: HashMap<blake3::Hash, wgpu::ShaderModule>,
    /// Bind group layouts by the slots they were made for, so programs with equal slots at a set
    /// share one. Programs are built through `&self`, hence the lock.
    set_layouts: Mutex<HashMap<blake3::Hash, wgpu::BindGroupLayout>>,
    /// Whether the device binds a format as a storage image with an access, found by trying it.
    storage_support: Mutex<HashMap<(wgpu::TextureFormat, wgpu::StorageTextureAccess), bool>>,
    pub(crate) render_pipelines: HashMap<blake3::Hash, wgpu::RenderPipeline>,
    pub(crate) compute_pipelines: HashMap<blake3::Hash, wgpu::ComputePipeline>,
    pub(crate) counters: Counters,
    /// The staging buffer of block-image transfers, made by the first and reused after.
    pub(crate) block_staging: Mutex<Option<crate::block_transfer::Staging>>,
    /// Whether the device runs draws whose instance counts a buffer holds.
    indirect_draws: bool,
}

/// Receives a completed renderer wall-time span on the calling thread.
pub type PhaseReporter = fn(&'static str, std::time::Duration);

pub(crate) struct PhaseSpan(Option<(PhaseReporter, &'static str, std::time::Instant)>);

impl PhaseSpan {
    pub(crate) fn start(reporter: Option<PhaseReporter>, name: &'static str) -> Self {
        Self(reporter.map(|report| (report, name, std::time::Instant::now())))
    }
}

impl Drop for PhaseSpan {
    fn drop(&mut self) {
        if let Some((report, name, start)) = self.0 {
            report(name, start.elapsed());
        }
    }
}

/// Gives each runtime its own number, so a handle from another runtime is refused.
static NEXT_RUNTIME: AtomicU64 = AtomicU64::new(1);

impl ProgramRuntime {
    /// Sets an optional phase timing sink; disabled phases do not read the clock.
    pub fn set_phase_reporter(&mut self, reporter: Option<PhaseReporter>) {
        self.phase_reporter = reporter;
    }

    #[must_use]
    pub fn new(
        device: wgpu::Device,
        authority: SubmissionAuthority,
        budget: AllocationBudget,
    ) -> Self {
        let sampler = worldrunner_render_post::contracts::CheckedSampler::new(
            &device,
            &crate::sampler::fixed_descriptor(),
        );
        let non_filtering_sampler = worldrunner_render_post::contracts::CheckedSampler::new(
            &device,
            &crate::sampler::non_filtering_descriptor(),
        );
        Self {
            device,
            authority,
            store: Store::default(),
            phase_reporter: None,
            registry: Registry::new(NEXT_RUNTIME.fetch_add(1, Ordering::Relaxed)),
            ledger: Ledger::default(),
            budget: AtomicU64::new(budget.0),
            viewer_counted: false,
            #[cfg(feature = "test-support")]
            fail_next: std::sync::atomic::AtomicBool::new(false),
            sampler,
            non_filtering_sampler,
            modules: HashMap::new(),
            set_layouts: Mutex::new(HashMap::new()),
            storage_support: Mutex::new(HashMap::new()),
            render_pipelines: HashMap::new(),
            compute_pipelines: HashMap::new(),
            counters: Counters::default(),
            block_staging: Mutex::new(None),
            indirect_draws: false,
        }
    }

    /// Records whether the device runs indirect draws, which render-gpu's negotiated device
    /// reports. Without it a draw whose count a buffer holds is refused when it is planned.
    pub fn set_indirect_draws_supported(&mut self, supported: bool) {
        self.indirect_draws = supported;
    }

    #[must_use]
    pub fn supports_indirect_draws(&self) -> bool {
        self.indirect_draws
    }

    #[must_use]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The authority every frame this runtime records into must come from.
    #[must_use]
    pub fn authority(&self) -> &SubmissionAuthority {
        &self.authority
    }

    #[must_use]
    pub fn budget(&self) -> AllocationBudget {
        AllocationBudget(self.budget.load(Ordering::Relaxed))
    }

    /// Descriptor bytes held now: live resources, released resources that submitted work may
    /// still use until [`collect`](Self::collect) sees that work complete, and the staging of
    /// readbacks and writes until their frames are cancelled, dropped or completed.
    #[must_use]
    pub fn live_bytes(&self) -> u64 {
        self.ledger.live_bytes()
    }

    /// The most descriptor bytes this runtime has held at once.
    #[must_use]
    pub fn peak_bytes(&self) -> u64 {
        self.ledger.peak_bytes()
    }

    /// What [`live_bytes`](Self::live_bytes) is made of, by the label each resource was created
    /// under and its shape, the greatest first. Released resources the GPU may still use are
    /// in it until [`collect`](Self::collect) frees them.
    #[must_use]
    pub fn holdings(&self) -> Vec<Holding> {
        self.ledger.holdings()
    }

    /// Frees released resources whose last use has completed on the GPU. Every allocation does
    /// this first. Returns whether any retired storage was collected.
    pub fn collect(&self) -> bool {
        self.store.collect(self.authority.completed_serial())
    }

    /// Admits `allocations` against the budget, less what the viewer holds in the census, on top
    /// of everything live, or refuses them by name before anything is created.
    pub(crate) fn admit(
        &self,
        allocations: &AllocationSet,
        note: Note,
    ) -> Result<Reservation, ProgramError> {
        self.collect();
        self.ledger.admit(
            &self.device.limits(),
            self.admission_budget(),
            (self.authority.census(), self.census_bytes()),
            allocations,
            note,
        )
    }

    /// The budget admission is held to: for a runtime that counts the viewer, no more than the
    /// census capacity, which the host may state after the runtime is made.
    fn admission_budget(&self) -> AllocationBudget {
        let budget = self.budget();
        match self.authority.census().capacity() {
            Some(capacity) if self.viewer_counted => AllocationBudget(budget.0.min(capacity)),
            _ => budget,
        }
    }

    /// What the census counts, when this runtime shares its budget with it: live resources
    /// plus reserved bytes, so admission sees reservations the census holds for planned work.
    fn census_bytes(&self) -> u64 {
        if self.viewer_counted {
            let census = self.authority.census();
            let Some(capacity) = census.capacity() else {
                // The census sums in u128; more than u64 holds leaves no room at all.
                return u64::try_from(census.snapshot().total()).unwrap_or(u64::MAX);
            };
            capacity.saturating_sub(census.free().unwrap_or(0))
        } else {
            0
        }
    }

    /// Makes the budget the device's: admission takes the viewer's bytes off it (see
    /// [`viewer_bytes`](Self::viewer_bytes)), so this runtime and the viewer, which count their
    /// storage in the one memory census of the authority, share one card. A runtime built
    /// without it has an allotment of its own, which bounds what it and its owners hold whatever
    /// else the renderer counts.
    pub fn count_viewer(&mut self) {
        self.viewer_counted = true;
    }

    /// The bytes admission takes off [`budget`](Self::budget) for the viewer: what the memory
    /// census of the authority counts that this runtime does not hold itself. Zero unless the
    /// runtime [counts the viewer](Self::count_viewer).
    #[must_use]
    pub fn viewer_bytes(&self) -> u64 {
        self.ledger.outside_bytes(self.census_bytes())
    }

    /// Checks that `encoder` records a frame the authority is preparing and that the device is
    /// still usable, so recorded work can only reach the queue through the authority.
    ///
    /// # Errors
    /// Fails with the device-loss message or when the encoder is not the authority's.
    pub(crate) fn recording(&self, encoder: &wgpu::CommandEncoder) -> Result<(), ProgramError> {
        self.authority.check_device()?;
        Publications::for_encoder(encoder)?;
        Ok(())
    }

    /// Makes the frame `encoder` records hold `shares`, the reservations of the resources a call
    /// reads or writes, until the frame is cancelled, dropped or completed on the GPU, whatever
    /// happens to the runtime meanwhile. Every entry point that records into a frame does this
    /// once its call is valid, so they share one retention rule.
    ///
    /// # Errors
    /// Fails with `ForeignAuthority` when `encoder` belongs to another authority and when it is
    /// not a frame being recorded.
    pub(crate) fn hold_for_frame(
        &self,
        encoder: &wgpu::CommandEncoder,
        shares: Vec<Arc<Reservation>>,
    ) -> Result<(), ProgramError> {
        Pins::new(&self.authority, shares).retain(encoder)
    }

    /// Whether the device binds `format` as a storage image with `access`, which also decides
    /// whether a texture of the format may be created for it. The device is asked once for each
    /// pair, by creating a layout entry and a one-texel texture and seeing whether it validates,
    /// so the answer includes the adapter's own format features and the features the device was
    /// made with.
    #[must_use]
    pub fn supports_storage_image(
        &self,
        format: wgpu::TextureFormat,
        access: wgpu::StorageTextureAccess,
    ) -> bool {
        let known = self
            .storage_support
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(format, access))
            .copied();
        if let Some(known) = known {
            return known;
        }
        let supported = self
            .guarded(|| {
                let entry = wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access,
                        format,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                };
                let _layout =
                    self.device
                        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                            label: Some("render-program storage probe"),
                            entries: &[entry],
                        });
                self.authority
                    .census()
                    .create_texture(
                        &self.device,
                        "render-program storage probe",
                        ResourceClass::Texture,
                        &wgpu::TextureDescriptor {
                            label: Some("render-program storage probe"),
                            size: wgpu::Extent3d {
                                width: 1,
                                height: 1,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format,
                            usage: wgpu::TextureUsages::STORAGE_BINDING,
                            view_formats: &[],
                        },
                    )
                    .map_err(|refusal| ProgramError::OverBudget {
                        required: refusal.bytes,
                        budget: refusal.free,
                    })
            })
            .is_ok_and(|result| result.is_ok());
        self.storage_support
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((format, access), supported);
        supported
    }

    /// Shader modules compiled so far; stages of one source share one.
    #[must_use]
    pub fn cached_modules(&self) -> usize {
        self.modules.len()
    }

    /// Render and compute pipelines built so far; equal programs and state share one.
    #[must_use]
    pub fn cached_pipelines(&self) -> usize {
        self.render_pipelines.len() + self.compute_pipelines.len()
    }

    /// What this runtime has built since it was made. Every count only rises, so a cost test
    /// compares a snapshot taken before a frame with one taken after.
    #[must_use]
    pub fn stats(&self) -> RuntimeStats {
        self.counters.snapshot()
    }

    /// Includes pipeline-cache use in subsequent diagnostics for this runtime.
    pub fn profile_pipeline_cache(&mut self, enabled: bool) {
        self.counters.profile_pipeline_cache(enabled);
    }

    /// The interned bind group layouts. A layout is only ever added, so a panic while the lock
    /// was held leaves the map consistent.
    pub(crate) fn lock_set_layouts(
        &self,
    ) -> MutexGuard<'_, HashMap<blake3::Hash, wgpu::BindGroupLayout>> {
        self.set_layouts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Total wall time spent building shader modules and pipelines for this runtime.
    #[must_use]
    pub fn shader_build_times(&self) -> [std::time::Duration; 2] {
        self.counters.build_times()
    }

    /// The compiled module for the source of a stage, built from the parsed naga module on first
    /// use. Every entry point of the source is in it.
    ///
    /// # Errors
    /// Fails when the device rejects the module.
    pub(crate) fn shader_module(
        &mut self,
        stage: &StageProgram,
    ) -> Result<wgpu::ShaderModule, ProgramError> {
        if let Some(module) = self.modules.get(&stage.module_key()) {
            return Ok(module.clone());
        }
        let started = std::time::Instant::now();
        let module = self.guarded(|| {
            self.device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(&stage.module().entry_point),
                    source: wgpu::ShaderSource::Naga(Cow::Owned(stage.naga_module().clone())),
                })
        })?;
        self.counters.module_built(started.elapsed());
        self.modules.insert(stage.module_key(), module.clone());
        Ok(module)
    }

    /// Runs `work` and reports a GPU validation error it caused as a named error instead of
    /// letting wgpu's default handler panic. Work that creates a resource the runtime admitted
    /// goes through [`guarded_allocation`](Self::guarded_allocation).
    pub(crate) fn guarded<T>(&self, work: impl FnOnce() -> T) -> Result<T, ProgramError> {
        guarded(&self.device, work)
    }

    /// Runs `work`, which creates the resource `reservation` admitted. When the device cannot
    /// allocate it, the device holds no more than the runtime already has: the budget drops to
    /// those bytes, so everything admitted from now on is within what the device gave, and the
    /// failure is reported as the budget refusing the allocation. The budget never rises again.
    /// The census reports a device failure as the error of `work`, which counts the same.
    pub(crate) fn guarded_allocation<T, E: Into<ProgramError>>(
        &self,
        reservation: &Reservation,
        work: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, ProgramError> {
        let result = self.guarded(work).and_then(|made| made.map_err(Into::into));
        #[cfg(feature = "test-support")]
        let result = if self.fail_next.swap(false, Ordering::Relaxed) {
            result.and(Err(ProgramError::OutOfDeviceMemory("injected".to_owned())))
        } else {
            result
        };
        match result {
            Err(ProgramError::OutOfDeviceMemory(_)) => {
                let required = self.ledger.live_bytes();
                let held = required.saturating_sub(reservation.bytes());
                let budget = self.budget.fetch_min(held, Ordering::Relaxed).min(held);
                Err(ProgramError::OverBudget { required, budget })
            }
            other => other,
        }
    }

    /// Makes the next guarded allocation fail as the device running out of memory, after its work ran.
    #[cfg(feature = "test-support")]
    pub fn fail_next_allocation(&self) {
        self.fail_next.store(true, Ordering::Relaxed);
    }
}

/// Runs `work` on `device` and reports a GPU error it caused as a named error instead of
/// letting wgpu's default handler panic: a validation error is [`ProgramError::Gpu`] and a failed
/// allocation is [`ProgramError::OutOfDeviceMemory`]. What the runtime prepares guards its
/// recording with this, so a dispatch recorded now and one recorded later by a frame fail alike.
pub(crate) fn guarded<T>(
    device: &wgpu::Device,
    work: impl FnOnce() -> T,
) -> Result<T, ProgramError> {
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = work();
    // Scopes pop innermost first. Both are popped before either is awaited, so neither is left
    // open when the first one reports an error. A validation error is the more specific cause.
    let validation = validation.pop();
    let memory = memory.pop();
    let validation = resolve(device, validation)?;
    let memory = resolve(device, memory)?;
    match validation.or(memory) {
        Some(error) => Err(program_error(&error)),
        None => Ok(value),
    }
}

/// The error a popped scope caught, if any.
fn resolve(
    device: &wgpu::Device,
    scope: impl Future<Output = Option<wgpu::Error>>,
) -> Result<Option<wgpu::Error>, ProgramError> {
    let mut pending = pin!(scope);
    let mut context = Context::from_waker(Waker::noop());
    // Native backends resolve the scope when it is popped; the poll covers a backend that
    // needs the device to make progress first.
    for _ in 0..PENDING_POLLS {
        if let Poll::Ready(error) = pending.as_mut().poll(&mut context) {
            return Ok(error);
        }
        poll_device(device)?;
    }
    Err(ProgramError::Gpu(
        "the error scope did not resolve".to_owned(),
    ))
}

/// The named error for what an error scope caught.
fn program_error(error: &wgpu::Error) -> ProgramError {
    match error {
        wgpu::Error::OutOfMemory { .. } => ProgramError::OutOfDeviceMemory(error.to_string()),
        _ => ProgramError::Gpu(error.to_string()),
    }
}

fn poll_device(device: &wgpu::Device) -> Result<(), ProgramError> {
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .map(|_| ())
        .map_err(|error| ProgramError::Gpu(error.to_string()))
}

/// Times a pending error scope is polled, with the device polled between.
const PENDING_POLLS: usize = 4;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_allocation_the_device_refuses_is_out_of_memory_and_any_other_error_is_the_gpu_rejecting()
    {
        let oom = wgpu::Error::OutOfMemory {
            source: "vkAllocateMemory failed".into(),
        };
        assert!(matches!(
            program_error(&oom),
            ProgramError::OutOfDeviceMemory(_)
        ));
        let invalid = wgpu::Error::Validation {
            source: "invalid".into(),
            description: "Texture is invalid".to_owned(),
        };
        assert_eq!(
            program_error(&invalid),
            ProgramError::Gpu("Texture is invalid".to_owned())
        );
        let internal = wgpu::Error::Internal {
            source: "driver".into(),
            description: "internal".to_owned(),
        };
        assert!(matches!(program_error(&internal), ProgramError::Gpu(_)));
    }

    #[test]
    fn an_out_of_memory_the_census_caught_lowers_the_budget() {
        use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
        use worldrunner_render_gpu::configuration::DriverAllocationError;
        use worldrunner_render_gpu::texture::UploadError;
        let refusal = || MemoryRefusal {
            owner: "big".into(),
            class: ResourceClass::Uniform,
            bytes: 16,
            free: 0,
            cause: Some(DriverAllocationError::OutOfMemory("device full".into())),
        };
        for upload in [false, true] {
            let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
            let runtime = ProgramRuntime::new(
                device,
                worldrunner_render_gpu::submission::SubmissionAuthority::new(queue),
                AllocationBudget(1 << 20),
            );
            let mut allocations = AllocationSet::default();
            allocations.buffer("big", 16, 1);
            let reservation = runtime.admit(&allocations, Note::new("big", "")).unwrap();
            let failed = if upload {
                let work = || Err::<(), _>(UploadError::Memory(refusal()));
                format!("{:?}", runtime.guarded_allocation(&reservation, work))
            } else {
                let work = || Err::<(), _>(refusal());
                format!("{:?}", runtime.guarded_allocation(&reservation, work))
            };
            assert!(failed.contains("OverBudget"), "{failed}");
            assert_eq!(runtime.budget(), AllocationBudget(0));
        }
    }
}
