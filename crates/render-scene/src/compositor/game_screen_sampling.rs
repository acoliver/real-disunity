//! Scoped evidence emitted by the original retained GameScreen preparation and stock draw.

#[cfg(feature = "test-support")]
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
#[cfg(feature = "test-support")]
use worldrunner_render_gpu::submission::{Publications, SubmissionAuthority, TransactionStatus};
use worldrunner_render_post::{AttachmentView, CopySource, PrepareContext};
#[cfg(feature = "test-support")]
use worldrunner_render_post::{StockCopyDraw, StockEncoderWitness};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SamplingRefusal {
    AlreadyArmed,
    DuplicateAttempt,
    ForeignTransaction,
    ForeignAuthority,
    ForeignScreen,
    ForeignTarget,
    InvalidTargetFormat,
    NotPreparing,
    NotRetained,
    InvalidSourceSubresource,
    InvalidBinding,
    InvalidShaderVariant,
    InvalidStockDescriptor,
    TargetAlias,
    DuplicatePreparation,
    DuplicateDraw,
    Omitted,
    Aborted,
}

#[cfg(feature = "test-support")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AttemptPhase {
    Armed,
    Active,
    ReturnedOk,
    ReturnedErr,
    Aborted,
}

#[cfg(feature = "test-support")]
struct SamplingState {
    screen: wgpu::Texture,
    target: wgpu::Texture,
    target_view: wgpu::TextureView,
    target_range: (u32, u32),
    expected_target_format: wgpu::TextureFormat,
    authority: SubmissionAuthority,
    clear: wgpu::Color,
    transaction: Option<Publications>,
    begin_witness: Option<StockEncoderWitness>,
    prepared_binding: Option<CopySource>,
    cache_reused: Option<bool>,
    prepared: bool,
    drawn: bool,
    refusal: Option<SamplingRefusal>,
    phase: Rc<Cell<AttemptPhase>>,
}

#[cfg(feature = "test-support")]
impl SamplingState {
    fn refuse(&mut self, refusal: SamplingRefusal) {
        self.refusal.get_or_insert(refusal);
    }

    fn begin(
        &mut self,
        encoder: &wgpu::CommandEncoder,
        screen: &wgpu::Texture,
        target: &AttachmentView,
        retained: bool,
        clear: wgpu::Color,
    ) {
        if !retained {
            self.refuse(SamplingRefusal::NotRetained);
        }
        if screen != &self.screen {
            self.refuse(SamplingRefusal::ForeignScreen);
        }
        if target.texture() != &self.target
            || target.view() != &self.target_view
            || (target.resource().mip, target.resource().layer) != self.target_range
        {
            self.refuse(SamplingRefusal::ForeignTarget);
        }
        if target.format() != self.expected_target_format {
            self.refuse(SamplingRefusal::InvalidTargetFormat);
        }
        if self.begin_witness.is_some() {
            self.refuse(SamplingRefusal::DuplicateAttempt);
            return;
        }
        self.clear = clear;
        let Ok(witness) = StockEncoderWitness::for_encoder(encoder) else {
            self.refuse(SamplingRefusal::ForeignTransaction);
            return;
        };
        let publications = witness.publications();
        self.validate_publications(publications);
        if !Publications::current()
            .is_some_and(|current| same_preparing_root(&current, publications))
        {
            self.refuse(SamplingRefusal::ForeignTransaction);
        }
        self.transaction = Some(publications.clone());
        self.begin_witness = Some(witness);
        if screen.dimension() != wgpu::TextureDimension::D2
            || screen.mip_level_count() != 1
            || screen.depth_or_array_layers() != 1
            || target.resource().mip != 0
            || target.resource().layer != 0
        {
            self.refuse(SamplingRefusal::InvalidSourceSubresource);
        }
        if screen.format() != wgpu::TextureFormat::Rgba8UnormSrgb {
            self.refuse(SamplingRefusal::InvalidSourceSubresource);
        }
    }

    fn validate_publications(&mut self, actual: &Publications) {
        if actual.status() != TransactionStatus::Preparing {
            self.refuse(SamplingRefusal::NotPreparing);
        }
        if !actual.authority().same_authority(&self.authority) {
            self.refuse(SamplingRefusal::ForeignAuthority);
        }
        if self.transaction.as_ref().is_some_and(|expected| {
            !expected.same_transaction(actual)
                || !expected.authority().same_authority(actual.authority())
        }) || !Publications::current()
            .is_some_and(|current| same_preparing_root(&current, actual))
        {
            self.refuse(SamplingRefusal::ForeignTransaction);
        }
    }

    fn prepared(
        &mut self,
        context: &PrepareContext<'_>,
        view: &AttachmentView,
        source: &CopySource,
        cached: bool,
    ) {
        if self.prepared {
            self.refuse(SamplingRefusal::DuplicatePreparation);
            return;
        }
        self.prepared = true;
        let publications = context.publications();
        self.validate_publications(&publications);
        if !view.retained() {
            self.refuse(SamplingRefusal::NotRetained);
        }
        if view.texture() != &self.screen
            || source
                .texture()
                .is_none_or(|texture| texture != &self.screen)
        {
            self.refuse(SamplingRefusal::ForeignScreen);
        }
        if view.resource().mip != 0
            || view.resource().layer != 0
            || self.screen.mip_level_count() != 1
            || self.screen.depth_or_array_layers() != 1
            || source.subresource() != Some((0, 0))
        {
            self.refuse(SamplingRefusal::InvalidSourceSubresource);
        }
        let original_view = source.view();
        if original_view.is_none_or(|bound| {
            bound.texture() != &self.screen || (!cached && bound != &view.sampled_view())
        }) || !source.has_original_draw()
        {
            self.refuse(SamplingRefusal::InvalidBinding);
        }
        if !source.bottom_first() {
            self.refuse(SamplingRefusal::InvalidShaderVariant);
        }
        self.prepared_binding = Some(source.clone());
        self.cache_reused = Some(cached);
    }

    fn drawn(&mut self, event: &StockCopyDraw<'_>) {
        if self.drawn {
            self.refuse(SamplingRefusal::DuplicateDraw);
            return;
        }
        self.drawn = true;
        self.validate_stock_event(event);
    }

    fn validate_stock_event(&mut self, event: &StockCopyDraw<'_>) {
        let source = event.source();
        if !self.prepared_binding.as_ref().is_some_and(|prepared| {
            prepared.same_binding(source)
                && prepared.texture() == source.texture()
                && prepared.view() == source.view()
                && prepared.subresource() == source.subresource()
                && source.has_original_draw()
                && source.bottom_first()
        }) {
            self.refuse(SamplingRefusal::InvalidBinding);
        }
        if source
            .texture()
            .is_some_and(|texture| texture == &self.target)
        {
            self.refuse(SamplingRefusal::TargetAlias);
        }
        let descriptor = event.descriptor();
        let Some(Some(color)) = descriptor.color_attachments.first() else {
            self.refuse(SamplingRefusal::InvalidStockDescriptor);
            return;
        };
        let Some(checked) = event.checked_color(0) else {
            self.refuse(SamplingRefusal::InvalidStockDescriptor);
            return;
        };
        let stock_id = event.raster_id();
        let entry = event.entry();
        let actual_witness = event.encoder_witness();
        let Some(begin_witness) = self.begin_witness.as_ref() else {
            self.refuse(SamplingRefusal::ForeignTransaction);
            return;
        };
        let witness_matches = actual_witness.is_some_and(|actual| {
            actual.same_encoder_slot(begin_witness)
                && same_preparing_root(actual.publications(), begin_witness.publications())
                && Publications::current().is_some_and(|current| {
                    same_preparing_root(&current, begin_witness.publications())
                        && current.authority().same_authority(&self.authority)
                })
        });
        let range = checked.range();
        let exact_range = range.mips == (0..1)
            && range.layers == (0..1)
            && range.aspect == wgpu::TextureAspect::All;
        let descriptor_matches = descriptor.color_attachments.len() == 1
            && descriptor.depth_stencil_attachment.is_none()
            && color.depth_slice.is_none()
            && color.resolve_target.is_none()
            && color.view == &self.target_view
            && checked.view() == color.view
            && checked.view().texture() == &self.target
            && checked.dimension() == wgpu::TextureViewDimension::D2
            && checked.format() == self.expected_target_format
            && checked.view().texture().sample_count() == 1
            && exact_range
            && matches!(color.ops.load, wgpu::LoadOp::Clear(value) if value == self.clear)
            && color.ops.store == wgpu::StoreOp::Store;
        if stock_id.occurrence != 0
            || stock_id.stage != worldrunner_render_post::StageId::new("stock geometry", 0)
            || entry.slot() != worldrunner_render_post::PassSlot::Opaque
            || entry.occurrence() != 0
            || !witness_matches
            || !descriptor_matches
        {
            self.refuse(SamplingRefusal::InvalidStockDescriptor);
        }
    }

    fn returned(&mut self, result_ok: bool, encoder: &wgpu::CommandEncoder) {
        if !result_ok {
            self.refuse(SamplingRefusal::Omitted);
            self.phase.set(AttemptPhase::ReturnedErr);
            return;
        }
        let Some(begin) = self.begin_witness.as_ref() else {
            self.refuse(SamplingRefusal::ForeignTransaction);
            self.phase.set(AttemptPhase::ReturnedOk);
            return;
        };
        let returned = StockEncoderWitness::for_encoder(encoder).ok();
        let matches = returned.as_ref().is_some_and(|actual| {
            actual.same_encoder_slot(begin)
                && same_preparing_root(actual.publications(), begin.publications())
                && Publications::current().is_some_and(|current| {
                    same_preparing_root(&current, begin.publications())
                        && current.authority().same_authority(&self.authority)
                })
        });
        if !matches {
            self.refuse(SamplingRefusal::ForeignTransaction);
        }
        self.phase.set(AttemptPhase::ReturnedOk);
    }

    fn finish(self) -> Result<(), SamplingRefusal> {
        if let Some(refusal) = self.refusal {
            return Err(refusal);
        }
        if self.phase.get() != AttemptPhase::ReturnedOk {
            return Err(match self.phase.get() {
                AttemptPhase::Aborted => SamplingRefusal::Aborted,
                AttemptPhase::ReturnedErr => SamplingRefusal::Omitted,
                _ => SamplingRefusal::Omitted,
            });
        }
        let Some(transaction) = &self.transaction else {
            return Err(SamplingRefusal::Omitted);
        };
        if transaction.status() != TransactionStatus::Preparing {
            return Err(SamplingRefusal::NotPreparing);
        }
        if !self.prepared || !self.drawn || self.cache_reused.is_none() {
            return Err(SamplingRefusal::Omitted);
        }
        Ok(())
    }
}

#[cfg(feature = "test-support")]
fn same_preparing_root(left: &Publications, right: &Publications) -> bool {
    left.same_transaction(right)
        && left.status() == TransactionStatus::Preparing
        && right.status() == TransactionStatus::Preparing
        && left.authority().same_authority(right.authority())
}

#[cfg(feature = "test-support")]
pub(crate) struct SamplingAttempt {
    phase: Rc<Cell<AttemptPhase>>,
    owner: bool,
}

#[cfg(feature = "test-support")]
impl SamplingAttempt {
    pub(crate) fn complete(mut self) {
        self.owner = false;
    }
}

#[cfg(feature = "test-support")]
impl Drop for SamplingAttempt {
    fn drop(&mut self) {
        if self.owner && self.phase.get() == AttemptPhase::Active {
            self.phase.set(AttemptPhase::Aborted);
        }
    }
}

#[cfg(feature = "test-support")]
pub(crate) struct GameScreenSampling {
    state: RefCell<Option<SamplingState>>,
}

#[cfg(feature = "test-support")]
impl GameScreenSampling {
    pub(crate) const fn new() -> Self {
        Self {
            state: RefCell::new(None),
        }
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn is_armed(&self) -> bool {
        self.state.borrow().is_some()
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn arm(
        &mut self,
        screen: &wgpu::Texture,
        target: &AttachmentView,
        authority: &SubmissionAuthority,
        expected_target_format: wgpu::TextureFormat,
    ) -> Result<(), SamplingRefusal> {
        let state = self.state.get_mut();
        if let Some(state) = state {
            state.refuse(SamplingRefusal::AlreadyArmed);
            return Err(SamplingRefusal::AlreadyArmed);
        }
        *state = Some(SamplingState {
            screen: screen.clone(),
            target: target.texture().clone(),
            target_view: target.view().clone(),
            target_range: (target.resource().mip, target.resource().layer),
            expected_target_format,
            authority: authority.clone(),
            clear: wgpu::Color::BLACK,
            transaction: None,
            begin_witness: None,
            prepared_binding: None,
            cache_reused: None,
            prepared: false,
            drawn: false,
            refusal: None,
            phase: Rc::new(Cell::new(AttemptPhase::Armed)),
        });
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn begin_attempt(&self) -> Option<SamplingAttempt> {
        let mut state = self.state.borrow_mut();
        let state = state.as_mut()?;
        if state.phase.get() != AttemptPhase::Armed {
            state.refuse(SamplingRefusal::DuplicateAttempt);
            return None;
        }
        state.phase.set(AttemptPhase::Active);
        Some(SamplingAttempt {
            phase: state.phase.clone(),
            owner: true,
        })
    }

    pub(crate) fn begin(
        &mut self,
        encoder: &wgpu::CommandEncoder,
        screen: &wgpu::Texture,
        target: &AttachmentView,
        retained: bool,
        clear: wgpu::Color,
    ) {
        if let Some(state) = self.state.get_mut() {
            state.begin(encoder, screen, target, retained, clear);
        }
    }

    pub(crate) fn prepared(
        &self,
        context: &PrepareContext<'_>,
        view: &AttachmentView,
        source: &CopySource,
        cached: bool,
    ) {
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.prepared(context, view, source, cached);
        }
    }

    pub(crate) fn preparation_failed(&self) {
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.refuse(SamplingRefusal::Omitted);
        }
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn drawn(&self, event: &StockCopyDraw<'_>) {
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.drawn(event);
        }
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn returned(&self, result_ok: bool, encoder: &wgpu::CommandEncoder) {
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.returned(result_ok, encoder);
        }
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn finish(&mut self) -> Option<Result<(), SamplingRefusal>> {
        self.state.get_mut().take().map(SamplingState::finish)
    }
}

#[cfg(not(feature = "test-support"))]
pub(crate) struct GameScreenSampling;

#[cfg(not(feature = "test-support"))]
impl GameScreenSampling {
    pub(crate) const fn new() -> Self {
        Self
    }

    pub(crate) fn begin(
        &mut self,
        _: &wgpu::CommandEncoder,
        _: &wgpu::Texture,
        _: &AttachmentView,
        _: bool,
        _: wgpu::Color,
    ) {
    }

    pub(crate) fn prepared(
        &self,
        _: &PrepareContext<'_>,
        _: &AttachmentView,
        _: &CopySource,
        _: bool,
    ) {
    }

    pub(crate) fn preparation_failed(&self) {}
}
