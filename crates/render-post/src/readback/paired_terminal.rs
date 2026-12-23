//! One-shot validation of the original terminal copy's concrete descriptors.

#[cfg(any(feature = "test-support", test))]
#[path = "paired_terminal/layout.rs"]
mod layout;
#[cfg(feature = "test-support")]
#[path = "paired_terminal/staging_binding.rs"]
mod staging_binding;
#[cfg(feature = "test-support")]
pub use layout::Layout;

#[cfg(test)]
#[path = "paired_terminal/layout_tests.rs"]
mod layout_tests;

#[cfg(feature = "test-support")]
pub(super) struct Command<'a> {
    pub source: &'a wgpu::Texture,
    pub staging: &'a wgpu::Buffer,
    pub lanes: u32,
    pub columns: u32,
    pub stride: [u32; 2],
    pub source_copy: wgpu::TexelCopyTextureInfo<'a>,
    pub destination_copy: wgpu::TexelCopyBufferInfo<'a>,
    pub extent: wgpu::Extent3d,
    pub expected_extent: [u32; 2],
    pub transaction: &'a worldrunner_render_gpu::submission::Publications,
}

#[cfg(feature = "test-support")]
pub(super) fn begin_emission(
    publications: &worldrunner_render_gpu::submission::Publications,
    encoder: &wgpu::CommandEncoder,
) -> Option<worldrunner_render_gpu::submission::chronology::IncompleteEmission> {
    use worldrunner_render_gpu::submission::chronology::{EventTag, begin_active_emission};

    match begin_active_emission(publications, encoder, EventTag::TerminalCopy) {
        Some(Ok(emission)) => Some(emission),
        Some(Err(_)) | None => None,
    }
}

#[cfg(feature = "test-support")]
pub(super) fn commit_emission(
    emission: Option<worldrunner_render_gpu::submission::chronology::IncompleteEmission>,
    publications: &worldrunner_render_gpu::submission::Publications,
    encoder: &wgpu::CommandEncoder,
) -> Option<worldrunner_render_gpu::submission::chronology::EmissionToken> {
    emission.and_then(|emission| emission.commit(publications, encoder).ok())
}

#[cfg(feature = "test-support")]
mod support {
    use std::{cell::RefCell, marker::PhantomData, rc::Rc};

    use super::{
        Command,
        layout::{self, CopySpec, SourceSpec, Spec, StagedSpec},
    };
    use worldrunner_render_gpu::submission::{Publications, TransactionStatus};

    use super::staging_binding::same_staging;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Fault {
        Busy,
        Foreign,
        Duplicate,
        Missing,
        Transaction,
        Refused,
        Descriptor(layout::Error),
    }

    #[derive(Debug)]
    pub struct TerminalStagingClaim {
        staging: wgpu::Buffer,
    }

    pub fn claim_staging(staging: &wgpu::Buffer) -> TerminalStagingClaim {
        TerminalStagingClaim {
            staging: staging.clone(),
        }
    }

    pub fn matches_claim(claim: &TerminalStagingClaim, staging: &wgpu::Buffer) -> bool {
        same_staging(&claim.staging, staging)
    }

    #[derive(Debug)]
    pub struct TerminalObservationResult {
        buffer: wgpu::Buffer,
        layout: layout::Layout,
        emission_token: Option<worldrunner_render_gpu::submission::chronology::EmissionToken>,
    }

    impl TerminalObservationResult {
        pub fn buffer(&self) -> &wgpu::Buffer {
            &self.buffer
        }

        pub const fn layout(&self) -> layout::Layout {
            self.layout
        }

        pub fn into_parts(self) -> (wgpu::Buffer, layout::Layout) {
            (self.buffer, self.layout)
        }

        pub fn emission_token(
            &self,
        ) -> Option<worldrunner_render_gpu::submission::chronology::EmissionToken> {
            self.emission_token
        }
    }

    struct Arm {
        owner: std::sync::Arc<()>,
        source: wgpu::Texture,
        staging: wgpu::Buffer,
        expected_extent: [u32; 2],
        request_cap: u64,
        device_limit: u64,
        transaction: Publications,
        command_count: usize,
        candidate: Option<Result<layout::Layout, Fault>>,
        result: Option<
            Result<
                (
                    layout::Layout,
                    Option<worldrunner_render_gpu::submission::chronology::EmissionToken>,
                ),
                Fault,
            >,
        >,
        staged: bool,
        admitted: bool,
        after_copy: bool,
        emission_token: Option<worldrunner_render_gpu::submission::chronology::EmissionToken>,
        command_refusal: Option<Fault>,
        fault: Option<Fault>,
    }

    thread_local! {
        static ACTIVE: RefCell<Option<Arm>> = const { RefCell::new(None) };
    }

    pub struct Observation {
        owner: std::sync::Arc<()>,
        finished: bool,
        _thread_bound: PhantomData<Rc<()>>,
    }

    impl Observation {
        pub fn owner_token(&self) -> std::sync::Arc<()> {
            self.owner.clone()
        }
    }

    pub(in crate::readback) struct Invocation {
        owner: std::sync::Arc<()>,
        closed: bool,
        _thread_bound: PhantomData<Rc<()>>,
    }

    impl Drop for Invocation {
        fn drop(&mut self) {
            if self.closed {
                return;
            }
            ACTIVE.with_borrow_mut(|active| {
                if let Some(arm) = active
                    .as_mut()
                    .filter(|arm| std::sync::Arc::ptr_eq(&self.owner, &arm.owner))
                {
                    latch_fault(&mut arm.fault, Fault::Missing);
                }
            });
        }
    }

    pub fn finish(
        receiver_owner: &std::sync::Arc<()>,
        receiver_staging: &wgpu::Buffer,
        mut observation: Observation,
    ) -> Result<TerminalObservationResult, Fault> {
        ACTIVE.with_borrow_mut(|active| {
            let Some(arm) = active.as_ref() else {
                return Err(Fault::Foreign);
            };
            if !finish_join_matches(
                owner_id(receiver_owner),
                receiver_staging,
                owner_id(&observation.owner),
                owner_id(&arm.owner),
                &arm.staging,
            ) || !std::sync::Arc::ptr_eq(&observation.owner, &arm.owner)
            {
                return Err(Fault::Foreign);
            }
            let mut arm = active.take().expect("owner checked");
            observation.finished = true;
            let staging = arm.staging;
            finish_with(arm.result.take(), arm.fault, |(layout, emission_token)| {
                TerminalObservationResult {
                    buffer: staging,
                    layout,
                    emission_token,
                }
            })
        })
    }

    fn owner_id(owner: &std::sync::Arc<()>) -> usize {
        std::sync::Arc::as_ptr(owner) as usize
    }

    fn latch_fault(fault: &mut Option<Fault>, next: Fault) {
        fault.get_or_insert(next);
    }

    fn latch_command_refusal(arm: &mut Arm, fault: Fault) {
        latch_fault(&mut arm.command_refusal, fault);
        latch_fault(&mut arm.fault, fault);
    }

    fn admission_refusal(command_refusal: Option<Fault>, fault: Option<Fault>) -> Option<Fault> {
        command_refusal.map(|refusal| fault.unwrap_or(refusal))
    }

    fn refuse<E>(
        fault: &mut Option<Fault>,
        command_refusal: &mut Option<Fault>,
        error: E,
    ) -> Result<(), E> {
        latch_fault(command_refusal, Fault::Refused);
        latch_fault(fault, Fault::Refused);
        Err(error)
    }

    #[cfg(test)]
    fn finish_result<T>(
        result: Option<Result<T, Fault>>,
        fault: Option<Fault>,
    ) -> Result<T, Fault> {
        finish_with(result, fault, |value| value)
    }

    fn finish_with<T, R>(
        result: Option<Result<T, Fault>>,
        fault: Option<Fault>,
        on_success: impl FnOnce(T) -> R,
    ) -> Result<R, Fault> {
        match result.unwrap_or(Err(Fault::Missing)) {
            Err(error) => Err(error),
            Ok(value) => match fault {
                Some(error) => Err(error),
                None => Ok(on_success(value)),
            },
        }
    }

    fn finish_join_matches<S: PartialEq>(
        receiver_owner: usize,
        receiver_staging: &S,
        observation_owner: usize,
        arm_owner: usize,
        arm_staging: &S,
    ) -> bool {
        receiver_owner == observation_owner
            && observation_owner == arm_owner
            && receiver_staging == arm_staging
    }

    impl Drop for Observation {
        fn drop(&mut self) {
            if self.finished {
                return;
            }
            ACTIVE.with_borrow_mut(|active| {
                if active
                    .as_ref()
                    .is_some_and(|arm| std::sync::Arc::ptr_eq(&self.owner, &arm.owner))
                {
                    active.take();
                }
            });
        }
    }

    pub fn reject_binding() -> Result<Observation, Fault> {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(arm) = active.as_mut() {
                arm.fault.get_or_insert(Fault::Foreign);
                arm.result = Some(Err(arm.fault.expect("fault just recorded")));
            }
            Err(Fault::Foreign)
        })
    }

    pub fn arm(
        source: &wgpu::Texture,
        staging: &wgpu::Buffer,
        expected_extent: [u32; 2],
        request_cap: u64,
        device_limit: u64,
        transaction: &Publications,
    ) -> Result<Observation, Fault> {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(previous) = active.as_mut() {
                latch_command_refusal(previous, Fault::Busy);
                previous.result = Some(Err(previous.fault.expect("fault just recorded")));
                return Err(Fault::Busy);
            }
            if transaction.status() != TransactionStatus::Preparing {
                return Err(Fault::Transaction);
            }
            let owner = std::sync::Arc::new(());
            *active = Some(Arm {
                owner: owner.clone(),
                source: source.clone(),
                staging: staging.clone(),
                expected_extent,
                request_cap,
                device_limit,
                transaction: transaction.clone(),
                command_count: 0,
                candidate: None,
                result: None,
                staged: false,
                admitted: false,
                after_copy: false,
                emission_token: None,
                command_refusal: None,
                fault: None,
            });
            Ok(Observation {
                owner,
                finished: false,
                _thread_bound: PhantomData,
            })
        })
    }

    pub fn admit(command: &Command<'_>) -> Result<Option<Invocation>, Fault> {
        ACTIVE.with_borrow_mut(|active| {
            let Some(arm) = active.as_mut() else {
                return Ok(None);
            };
            arm.command_count += 1;
            if arm.admitted || arm.after_copy || arm.result.is_some() || arm.command_count > 1 {
                let fault = if command.source != &arm.source || command.staging != &arm.staging {
                    Fault::Foreign
                } else {
                    Fault::Duplicate
                };
                latch_fault(&mut arm.fault, fault);
                arm.candidate = Some(Err(arm.fault.expect("fault just recorded")));
                arm.result = Some(Err(arm.fault.expect("fault just recorded")));
                return Err(arm.fault.expect("fault just recorded"));
            }
            if command.source != &arm.source
                || command.staging != &arm.staging
                || command.source_copy.texture != command.source
                || command.destination_copy.buffer != command.staging
            {
                latch_fault(&mut arm.fault, Fault::Foreign);
                arm.candidate = Some(Err(arm.fault.expect("fault just recorded")));
                arm.result = Some(Err(arm.fault.expect("fault just recorded")));
                return Err(arm.fault.expect("fault just recorded"));
            }
            if command.expected_extent != arm.expected_extent
                || command.transaction.status() != TransactionStatus::Preparing
                || !command.transaction.same_transaction(&arm.transaction)
            {
                latch_fault(&mut arm.fault, Fault::Transaction);
                arm.candidate = Some(Err(arm.fault.expect("fault just recorded")));
                arm.result = Some(Err(arm.fault.expect("fault just recorded")));
                return Err(arm.fault.expect("fault just recorded"));
            }
            let source = command.source;
            let staging = command.staging;
            let candidate = layout::validate(&Spec {
                expected_size: arm.expected_extent,
                source: SourceSpec {
                    size: source.size(),
                    dimension: source.dimension(),
                    format: source.format(),
                    mip_count: source.mip_level_count(),
                    sample_count: source.sample_count(),
                    usage: source.usage(),
                },
                copy: CopySpec {
                    lanes: command.lanes,
                    columns: command.columns,
                    stride: command.stride,
                    aspect: command.source_copy.aspect,
                    mip_level: command.source_copy.mip_level,
                    origin: command.source_copy.origin,
                    layout: command.destination_copy.layout,
                    extent: command.extent,
                },
                staging: StagedSpec {
                    size: staging.size(),
                    usage: staging.usage(),
                    map_len: staging.size(),
                    request_cap: arm.request_cap,
                    device_limit: arm.device_limit,
                },
            })
            .map_err(Fault::Descriptor);
            if let Err(error) = candidate {
                latch_fault(&mut arm.fault, error);
                arm.candidate = Some(Err(arm.fault.expect("fault just recorded")));
                arm.result = Some(Err(arm.fault.expect("fault just recorded")));
                return Err(arm.fault.expect("fault just recorded"));
            }
            if let Some(error) = admission_refusal(arm.command_refusal, arm.fault) {
                arm.candidate = Some(Err(error));
                arm.result = Some(Err(error));
                return Err(error);
            }
            arm.candidate = Some(candidate);
            arm.admitted = true;
            Ok(Some(Invocation {
                owner: arm.owner.clone(),
                closed: false,
                _thread_bound: PhantomData,
            }))
        })
    }

    pub fn complete_emission(
        mut invocation: Invocation,
        token: Option<worldrunner_render_gpu::submission::chronology::EmissionToken>,
    ) {
        ACTIVE.with_borrow_mut(|active| {
            let Some(arm) = active.as_mut() else {
                return;
            };
            if !std::sync::Arc::ptr_eq(&invocation.owner, &arm.owner)
                || !arm.admitted
                || arm.after_copy
            {
                latch_fault(&mut arm.fault, Fault::Foreign);
                arm.result = Some(Err(arm.fault.expect("fault just recorded")));
                return;
            }
            let Some(token) = token else {
                latch_fault(&mut arm.fault, Fault::Missing);
                arm.result = Some(Err(arm.fault.expect("fault just recorded")));
                return;
            };
            let layout = match arm.candidate.take().unwrap_or(Err(Fault::Missing)) {
                Ok(layout) => layout,
                Err(error) => {
                    latch_fault(&mut arm.fault, error);
                    arm.result = Some(Err(arm.fault.expect("fault just recorded")));
                    return;
                }
            };
            arm.after_copy = true;
            arm.emission_token = Some(token);
            arm.candidate = Some(Ok(layout));
            invocation.closed = true;
        });
    }

    pub fn stage(transaction: &Publications) {
        ACTIVE.with_borrow_mut(|active| {
            let Some(arm) = active.as_mut() else {
                return;
            };
            if let Some(Err(error)) = arm.result.as_ref() {
                arm.fault.get_or_insert(*error);
                return;
            }
            if let Some(fault) = arm.fault {
                arm.result = Some(Err(fault));
                return;
            }
            if arm.result.is_some() || arm.staged {
                let fault = arm.fault.get_or_insert(Fault::Duplicate);
                arm.result = Some(Err(*fault));
                return;
            }
            if arm.command_count != 1 || !arm.admitted || !arm.after_copy {
                latch_fault(
                    &mut arm.fault,
                    if arm.command_count == 0 {
                        Fault::Missing
                    } else {
                        Fault::Duplicate
                    },
                );
                return;
            }
            if transaction.status() != TransactionStatus::Preparing
                || !transaction.same_transaction(&arm.transaction)
            {
                latch_fault(&mut arm.fault, Fault::Transaction);
                return;
            }
            arm.staged = true;
        });
    }

    pub fn stage_failed() {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(arm) = active.as_mut() {
                arm.fault.get_or_insert(Fault::Missing);
            }
        });
    }

    pub fn rejected_busy() {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(arm) = active.as_mut() {
                latch_command_refusal(arm, Fault::Busy);
            }
        });
    }

    pub fn reject_refusal<E>(error: E) -> Result<(), E> {
        ACTIVE.with_borrow_mut(|active| match active.as_mut() {
            Some(arm) => refuse(&mut arm.fault, &mut arm.command_refusal, error),
            None => Err(error),
        })
    }

    pub fn commit(transaction: &Publications) {
        ACTIVE.with_borrow_mut(|active| {
            let Some(arm) = active.as_mut() else {
                return;
            };
            if arm.result.is_some() {
                arm.fault.get_or_insert(Fault::Duplicate);
                arm.result = Some(Err(arm.fault.expect("fault just recorded")));
                return;
            }
            if let Some(fault) = arm.fault {
                arm.result = Some(Err(fault));
                return;
            }
            if arm.command_count == 0 || !arm.admitted || !arm.after_copy {
                arm.result = Some(Err(Fault::Missing));
                return;
            }
            if arm.command_count > 1 {
                arm.result = Some(Err(Fault::Duplicate));
                return;
            }
            if transaction.status() != TransactionStatus::Preparing
                || !transaction.same_transaction(&arm.transaction)
            {
                arm.result = Some(Err(Fault::Transaction));
                return;
            }
            if !arm.staged {
                arm.result = Some(Err(Fault::Missing));
                return;
            }
            let candidate = arm.candidate.take().unwrap_or(Err(Fault::Missing));
            arm.result = Some(candidate.and_then(|layout| {
                arm.emission_token
                    .take()
                    .map(|token| (layout, Some(token)))
                    .ok_or(Fault::Missing)
            }));
        });
    }

    #[cfg(test)]
    mod tests {
        use super::{
            Fault, admission_refusal, finish_join_matches, finish_result, finish_with, latch_fault,
            refuse,
        };

        #[test]
        fn finish_requires_the_original_owner_and_staging_identity() {
            assert!(finish_join_matches(11, &22, 11, 11, &22));
            assert!(!finish_join_matches(12, &22, 11, 11, &22));
            assert!(!finish_join_matches(11, &22, 11, 13, &22));
            assert!(!finish_join_matches(11, &23, 11, 11, &22));
        }

        #[test]
        fn faults_after_success_and_caught_busy_rejection_are_sticky() {
            assert_eq!(
                finish_result(Some(Ok(7)), Some(Fault::Duplicate)),
                Err(Fault::Duplicate)
            );
            assert_eq!(
                finish_result(Some(Ok(7)), Some(Fault::Foreign)),
                Err(Fault::Foreign)
            );
            assert_eq!(
                finish_result(Some(Ok(7)), Some(Fault::Busy)),
                Err(Fault::Busy)
            );
            assert_eq!(
                finish_result(Some(Ok(7)), Some(Fault::Refused)),
                Err(Fault::Refused)
            );
            let mut fault = None;
            latch_fault(&mut fault, Fault::Busy);
            latch_fault(&mut fault, Fault::Refused);
            assert_eq!(fault, Some(Fault::Busy));
            let mut refusal = None;
            let mut command_refusal = None;
            assert_eq!(
                refuse(&mut refusal, &mut command_refusal, "original"),
                Err("original")
            );
            assert_eq!(refusal, Some(Fault::Refused));
            assert_eq!(command_refusal, Some(Fault::Refused));
            assert_eq!(refuse(&mut None, &mut None, "unarmed"), Err("unarmed"));
        }

        #[test]
        fn admission_sticks_local_refusal_but_ignores_proof_only_faults() {
            assert_eq!(
                admission_refusal(Some(Fault::Busy), Some(Fault::Busy)),
                Some(Fault::Busy)
            );
            assert_eq!(
                admission_refusal(Some(Fault::Refused), Some(Fault::Refused)),
                Some(Fault::Refused)
            );
            assert_eq!(admission_refusal(None, Some(Fault::Missing)), None);
            assert_eq!(admission_refusal(None, None), None);
        }

        #[test]
        fn original_encode_error_precedes_later_faults_and_unarmed_is_missing() {
            assert_eq!(
                finish_result::<u8>(Some(Err(Fault::Transaction)), Some(Fault::Busy)),
                Err(Fault::Transaction)
            );
            assert_eq!(finish_result::<u8>(None, None), Err(Fault::Missing));
            assert_eq!(finish_result(Some(Ok(7)), None), Ok(7));
        }

        #[test]
        fn finish_with_moves_the_success_value_once_only_after_fault_checks() {
            use std::cell::Cell;

            let moved = Cell::new(0);
            assert_eq!(
                finish_with(Some(Ok(7)), None, |value| {
                    moved.set(moved.get() + 1);
                    value
                }),
                Ok(7)
            );
            assert_eq!(moved.get(), 1);

            let moved = Cell::new(0);
            assert_eq!(
                finish_with(Some(Ok(7)), Some(Fault::Duplicate), |value| {
                    moved.set(moved.get() + 1);
                    value
                }),
                Err(Fault::Duplicate)
            );
            assert_eq!(moved.get(), 0);
            assert_eq!(
                finish_with::<u8, _>(Some(Ok(7)), Some(Fault::Missing), |value| {
                    moved.set(moved.get() + 1);
                    value
                }),
                Err(Fault::Missing)
            );
            assert_eq!(moved.get(), 0);
            assert_eq!(
                finish_with::<u8, _>(Some(Err(Fault::Transaction)), Some(Fault::Busy), |_| 9),
                Err(Fault::Transaction)
            );
            assert_eq!(finish_with::<u8, _>(None, None, |_| 9), Err(Fault::Missing));
        }
    }
}

#[cfg(feature = "test-support")]
pub use support::{Fault, Observation, TerminalObservationResult, TerminalStagingClaim};
#[cfg(feature = "test-support")]
pub(super) use support::{
    admit, arm, claim_staging, commit, finish, matches_claim, reject_binding, reject_refusal,
    rejected_busy, stage, stage_failed,
};

#[cfg(feature = "test-support")]
pub(super) fn complete_emission(
    invocation: Option<support::Invocation>,
    token: Option<worldrunner_render_gpu::submission::chronology::EmissionToken>,
) {
    if let Some(invocation) = invocation {
        support::complete_emission(invocation, token);
    }
}

#[cfg(not(feature = "test-support"))]
pub(super) fn commit(_transaction: &worldrunner_render_gpu::submission::Publications) {}
#[cfg(not(feature = "test-support"))]
pub(super) fn stage(_transaction: &worldrunner_render_gpu::submission::Publications) {}
#[cfg(not(feature = "test-support"))]
pub(super) fn stage_failed() {}
#[cfg(not(feature = "test-support"))]
pub(super) fn rejected_busy() {}
#[cfg(not(feature = "test-support"))]
pub(super) fn reject_refusal<E>(error: E) -> Result<(), E> {
    Err(error)
}
