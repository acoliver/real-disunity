use super::{
    AdoptedFit, AdoptionState, DepthRange, DepthReducer, PendingReduction, ProductSource,
    ReductionSources, SdsmError, SdsmSettings,
};
use crate::frame::metadata::FrameProduct;
use worldrunner_render_gpu::submission::capture::WriteKey;

/// Resource ownership and adoption are shared by interactive and capture callers.
/// Rebinding a resized/replaced metadata product invalidates every outstanding ticket.
#[derive(Debug)]
pub struct DepthFitting {
    reducer: DepthReducer,
    state: AdoptionState,
    depth: wgpu::Texture,
    coverage: wgpu::Texture,
}
impl DepthFitting {
    pub fn new(
        census: &worldrunner_render_gpu::census::MemoryCensus,
        device: &wgpu::Device,
        settings: SdsmSettings,
        source: ReductionSources<'_>,
    ) -> Result<Self, SdsmError> {
        let reducer = make_reducer(census, device, source)?;
        Ok(Self {
            reducer,
            state: AdoptionState::new(settings)?,
            depth: source.depth.texture().clone(),
            coverage: source.coverage.texture().clone(),
        })
    }
    pub fn rebind(
        &mut self,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        device: &wgpu::Device,
        source: ReductionSources<'_>,
    ) -> Result<bool, SdsmError> {
        if self.depth == *source.depth.texture() && self.coverage == *source.coverage.texture() {
            return Ok(false);
        }
        let reducer = make_reducer(census, device, source)?;
        self.state.invalidate();
        self.reducer = reducer;
        self.depth = source.depth.texture().clone();
        self.coverage = source.coverage.texture().clone();
        Ok(true)
    }
    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source_frame: u64,
        key: WriteKey,
    ) -> Result<PendingReduction, SdsmError> {
        self.reducer
            .encode(device, encoder, self.state.ticket(source_frame), key)
    }
    pub fn complete(
        &mut self,
        ticket: &super::ReductionTicket,
        reading: Result<DepthRange, SdsmError>,
    ) -> Result<(), SdsmError> {
        match reading {
            Ok(depth) => self.state.complete(ticket, depth),
            Err(error) => {
                self.state.invalidate();
                Err(error)
            }
        }
    }
    pub fn adopt(
        &mut self,
        frame: u64,
        clip_meters: [f32; 2],
    ) -> Result<Option<AdoptedFit>, SdsmError> {
        self.state.adopt(frame, clip_meters)
    }
    pub fn adopt_at(
        &mut self,
        frame: u64,
        clip: [f32; 2],
        elapsed: std::time::Duration,
    ) -> Result<Option<AdoptedFit>, SdsmError> {
        self.state.adopt_at(frame, clip, elapsed)
    }
    pub fn invalidate_pending(&mut self) {
        self.state.invalidate_pending();
    }
    pub fn invalidate(&mut self) {
        self.state.invalidate();
    }
    pub(super) fn set_timing(&mut self, timing: worldrunner_render_post::TimingState) {
        self.reducer.set_timing(timing);
    }
    pub fn reducer(&self) -> &DepthReducer {
        &self.reducer
    }
    pub fn ticket(&self, source_frame: u64) -> super::ReductionTicket {
        self.state.ticket(source_frame)
    }
}
fn make_reducer(
    census: &worldrunner_render_gpu::census::MemoryCensus,
    device: &wgpu::Device,
    source: ReductionSources<'_>,
) -> Result<DepthReducer, SdsmError> {
    DepthReducer::new(
        census,
        device,
        ProductSource {
            product: FrameProduct::linear_depth(0),
            attachment: source.depth,
        },
        ProductSource {
            product: FrameProduct::normals(),
            attachment: source.coverage,
        },
    )
}
