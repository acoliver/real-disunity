use super::{
    BorrowedFeature, ComposedFrameInput, FrameCamera, FrameRenderer, PassPlan, depth_prefix,
    frozen, offscreen, pass_plan, stock_plan,
};

impl FrameRenderer {
    pub(super) fn encode_composed_frame(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        plan: PassPlan<'_>,
        program: Option<&worldrunner_render_program::offscreen::AdmittedOffscreen>,
        features: &mut [BorrowedFeature<'_>],
        input: &ComposedFrameInput<'_>,
    ) -> Result<(), FrameError> {
        let expected = take_expected(&mut self.capture_state)?;
        let config = self.targets().config();
        let frame = &input.frame.uniform;
        let shadow = input.frame.shadow;
        self.game_camera
            .set(&FrameCamera::of(frame, self.frame_slot));
        self.validate_environment_conventions(frame.specular_convention)?;
        let listed = self.with_prefix_prepass(encoder, plan)?;
        let PassPlan { passes, views } = listed
            .as_ref()
            .map_or(plan, depth_prefix::ListedPlan::as_plan);
        worldrunner_render_gpu::submission::Publications::for_encoder(encoder)?;
        self.publish_game_inputs();
        let opaque = pass_plan::OpaqueRouting::new(passes, input.mesh_alpha);
        self.set_water_input(frame, shadow, encoder, &opaque)?;
        let declarations: Vec<_> = features
            .iter()
            .map(|feature| feature.declaration.clone())
            .collect();
        let environment = stock_plan::Environment {
            config,
            frame: *frame,
            slot: self.frame_slot,
            ssao: self.ssao.as_ref(),
            ssr: self.ssr.as_ref(),
            water: self.game.replaces.stock_water(self.water.as_ref()),
            velocity: self.chain.targets().velocity_texture().cloned(),
            ssao_requested: self.ssao_requested,
            ssr_requested: self.ssr_requested,
            overlay_depth: self.overlay.needs_depth(),
            shadow: shadow.is_some(),
        };
        let authored = stock_plan::Authored {
            opaque,
            views,
            features: &declarations,
        };
        let parts = stock_plan::Parts {
            cache: &self.plan_cache,
            chain: &mut self.chain,
            snapshots: &mut self.snapshots,
            overlay: &mut self.overlay,
            expected: expected.as_ref(),
        };
        let mut planned = stock_plan::plan_frame(device, parts, &environment, &authored)?;
        let (schedule, views) = (planned.schedule.clone(), planned.views.clone());
        let views = views.as_slice();
        self.publish_game_snapshots(schedule.request);
        let mut combined = planned.features(features);
        frozen::encode_frozen_plan(
            &mut self.chain,
            device,
            encoder,
            &worldrunner_render_post::FramePlan {
                entries: offscreen::authored_entries(program, &schedule.passes),
                views,
                requested: &[],
            },
            &mut combined,
        )?;
        self.record_game_work(encoder)?;
        self.publish_snapshots(encoder, schedule.request);
        self.stage_temporal_history(encoder, frame)
    }
}

use crate::water::planning::{SnapshotRequest, snapshot_request};
use worldrunner_render_gpu::submission::capture::WriteKey;
use worldrunner_render_post::{FeatureDeclaration, FrameError};

pub(crate) struct ExpectedWrites {
    pub(crate) slot: usize,
    pub(crate) total: SnapshotRequest,
    pub(crate) retained: Vec<(usize, SnapshotRequest)>,
}

impl ExpectedWrites {
    pub(crate) fn check_retained(
        &self,
        slot: usize,
        retained: &[FeatureDeclaration],
    ) -> Result<(), FrameError> {
        if slot != self.slot {
            return Err(mismatch(format!("slot expected {}, got {slot}", self.slot)));
        }
        for (index, expected) in &self.retained {
            let actual = retained.get(*index).map(declaration_request);
            if actual != Some(*expected) {
                return Err(mismatch(format!(
                    "slot {slot} feature {index} expected {expected:?}, got {actual:?}"
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn check(
        &self,
        slot: usize,
        total: SnapshotRequest,
        retained: &[FeatureDeclaration],
    ) -> Result<(), FrameError> {
        self.check_retained(slot, retained)?;
        if total != self.total {
            return Err(mismatch(format!(
                "slot {slot} total expected {:?}, got {total:?}",
                self.total
            )));
        }
        Ok(())
    }
}

pub(crate) enum CaptureState {
    Idle,
    Pending(ExpectedWrites),
    Spent,
}

pub(crate) fn take_expected(
    state: &mut CaptureState,
) -> Result<Option<ExpectedWrites>, FrameError> {
    match std::mem::replace(state, CaptureState::Spent) {
        CaptureState::Idle => {
            *state = CaptureState::Idle;
            Ok(None)
        }
        CaptureState::Pending(expected) => Ok(Some(expected)),
        CaptureState::Spent => Err(mismatch("capture guard already consumed".into())),
    }
}

pub struct SceneCapture<'r> {
    renderer: &'r mut FrameRenderer,
    keys: Vec<WriteKey>,
}

impl SceneCapture<'_> {
    pub fn keys(&self) -> &[WriteKey] {
        &self.keys
    }

    pub fn renderer(&mut self) -> &mut FrameRenderer {
        self.renderer
    }
}

impl Drop for SceneCapture<'_> {
    fn drop(&mut self) {
        self.renderer.capture_state = CaptureState::Idle;
    }
}

impl FrameRenderer {
    pub fn scene_capture<'r>(
        &'r mut self,
        device: &wgpu::Device,
        scene: &crate::draw::SceneGpu,
        authored: &[FeatureDeclaration],
    ) -> Result<SceneCapture<'r>, FrameError> {
        if !matches!(self.capture_state, CaptureState::Idle) {
            return Err(mismatch("capture already active or spent".into()));
        }
        let (keys, expected) = self.scene_effects(device, scene, authored)?;
        self.capture_state = CaptureState::Pending(expected);
        Ok(SceneCapture {
            renderer: self,
            keys,
        })
    }

    fn scene_effects(
        &mut self,
        device: &wgpu::Device,
        scene: &crate::draw::SceneGpu,
        authored: &[FeatureDeclaration],
    ) -> Result<(Vec<WriteKey>, ExpectedWrites), FrameError> {
        self.validate_scene_mesh_alpha(scene)?;
        let expected = collect_expected(self, Some(scene), authored)?;
        let keys = self.capture_effect_keys_for_suffix(device, expected.total)?;
        Ok((keys, expected))
    }

    pub(crate) fn capture_request(&self) -> Result<ExpectedWrites, FrameError> {
        collect_expected(self, None, &[])
    }

    pub(crate) fn capture_scene_request(
        &self,
        scene: &crate::draw::SceneGpu,
    ) -> Result<ExpectedWrites, FrameError> {
        collect_expected(self, Some(scene), &[])
    }
}

fn collect_expected(
    frame: &FrameRenderer,
    scene: Option<&crate::draw::SceneGpu>,
    authored: &[FeatureDeclaration],
) -> Result<ExpectedWrites, FrameError> {
    let slot = frame.frame_slot;
    let mut retained = frame.capture_retained.clone();
    let mut total = retained
        .iter()
        .map(|(_, request)| *request)
        .fold(SnapshotRequest::default(), SnapshotRequest::union);
    for installed in &frame.game.factories {
        let reads = installed.factory.capture_snapshot_reads(slot)?;
        if !installed.reservation.covers(reads) {
            return Err(FrameError::FeaturePreparation {
                feature: installed.factory.name(),
                reason: format!(
                    "slot {slot} feature {} selected {reads:?} beyond reservation {:?}",
                    installed.retained_index, installed.reservation
                ),
            });
        }
        let request = snapshot_request(&reads.resources());
        retained.push((installed.retained_index, request));
        total = total.union(request);
    }
    let alpha = scene.is_some_and(|scene| frame.ssr.is_some() && scene.uses_stock_mesh_alpha());
    total = total.union(crate::water::planning::stock_snapshot_request(
        frame.ssr.is_some(),
        frame.stock_water().is_some(),
        alpha,
    ));
    if frame.snapshot_overlay_depth() {
        total = total.union(snapshot_request(&[
            worldrunner_render_post::ResourceRef::new("post-water depth"),
        ]));
    }
    for declaration in authored {
        total = total.union(declaration_request(declaration));
    }
    Ok(ExpectedWrites {
        slot,
        total,
        retained,
    })
}

pub(crate) fn declaration_request(declaration: &FeatureDeclaration) -> SnapshotRequest {
    let reads: Vec<_> = declaration
        .passes
        .iter()
        .flat_map(|pass| pass.reads.iter().copied())
        .collect();
    snapshot_request(&reads)
}

fn mismatch(reason: String) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "frame snapshots",
        reason,
    }
}

#[cfg(test)]
mod tests {
    use super::{CaptureState, ExpectedWrites, take_expected};
    use crate::water::planning::SnapshotRequest;

    #[test]
    fn expected_writes_rejects_a_different_slot() {
        let expected = ExpectedWrites {
            slot: 1,
            total: SnapshotRequest::default(),
            retained: Vec::new(),
        };
        let error = expected
            .check(0, SnapshotRequest::default(), &[])
            .unwrap_err();
        assert!(error.to_string().contains("slot expected 1, got 0"));
    }

    #[test]
    fn capture_state_refuses_a_second_use() {
        let mut state = CaptureState::Pending(ExpectedWrites {
            slot: 0,
            total: SnapshotRequest::default(),
            retained: Vec::new(),
        });
        assert!(take_expected(&mut state).unwrap().is_some());
        assert!(take_expected(&mut state).is_err());
    }

    #[test]
    fn expected_writes_refuses_total_mismatch_in_both_directions() {
        let none = SnapshotRequest::default();
        let color = SnapshotRequest {
            color: true,
            ..none
        };
        for (expected, actual) in [(none, color), (color, none)] {
            let contract = ExpectedWrites {
                slot: 0,
                total: expected,
                retained: Vec::new(),
            };
            let error = contract.check(0, actual, &[]).unwrap_err().to_string();
            assert!(error.contains(&format!("total expected {expected:?}, got {actual:?}")));
        }
    }
}
