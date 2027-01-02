//! Making room in the runtime's storage budget: what the snapshot being adapted does not name is
//! given back, least recently named first, before an allocation is refused.
//!
//! Three kinds of storage can go: stored meshes and textures, which the adapter reads again when a
//! later snapshot names them, and render textures, which the state makes again, empty, when a
//! later frame names them. A snapshot names a render texture when a record reads or draws into it
//! or a property of a material, a renderer or the globals holds it. Anything the snapshot names
//! stays, so the room is never taken from the work being mapped.

use std::collections::BTreeSet;
use std::sync::Arc;

use worldrunner_disunity_runtime::is_mesh_version_identity;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::runtime::ProgramRuntime;
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;
use worldrunner_render_program::unity::offscreen::{OffscreenError, OffscreenState};
use worldrunner_world_simulation::graphics::{
    OffscreenWork, PropertyValue, RenderTextureId, TextureRef,
};

use super::super::frame::{Reclaimed, Report};
use super::super::ids;
use super::super::settle::wait_and_collect;
use super::texture_refs::{SectionNames, SectionReferences, add_name};
use super::{OffscreenAdapter, Stored};

/// The bytes by which the budget refused an allocation, when that is why `error` is.
fn shortfall(error: &OffscreenError) -> Option<u64> {
    match error {
        OffscreenError::Program(ProgramError::OverBudget { required, budget }) => {
            Some(required.saturating_sub(*budget).max(1))
        }
        _ => None,
    }
}

/// How giving storage back gets the GPU to finish with it. Released storage counts against the
/// budget until the last submission that used it has completed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Settling {
    /// The caller submits and waits for its own work, so reclaiming waits for every submission so
    /// far and the bytes it gave back are free when it returns.
    Wait,
    /// The viewer submits the work in a frame of its own, so reclaiming collects only what the
    /// GPU has already finished and never waits for the viewer's submission. The bytes of work
    /// still in flight stay counted, and an allocation they leave without room is refused as
    /// over budget until a later frame collects them.
    Poll,
}

impl Settling {
    /// Frees the released storage the GPU has finished with, after waiting for it under
    /// [`Wait`](Self::Wait).
    fn collect(self, runtime: &ProgramRuntime) {
        let phase = crate::update_timing::Profile::span("reclaim_poll");
        let span = worldrunner_scene_viewer::cpu_profile::CpuProfile::span("offscreen_poll");
        // Tuple fields drop in order, so the inner span closes first.
        let spans = (span, phase);
        match self {
            Self::Wait => wait_and_collect(runtime, spans),
            Self::Poll => {
                // A poll that fails leaves the completed count where it was, which frees less.
                let _ = runtime.device().poll(wgpu::PollType::Poll);
                drop(spans);
                runtime.collect();
            }
        }
    }
}

/// What can be given back. The order is the order among equally old holdings: meshes, then
/// uploaded textures, then render textures, whose contents cost the most to make again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Holding {
    Mesh(u64),
    Texture(u64),
    Target(TextureId),
}

/// Stored assets and render targets have separate identity spaces.
pub(super) struct TextureReferences {
    pub(super) stored: Arc<BTreeSet<u64>>,
    pub(super) targets: BTreeSet<TextureId>,
    pub(super) temporaries: BTreeSet<TextureId>,
    pub(super) draw_meshes: Vec<u64>,
}

fn note_work_assets(work: &OffscreenWork, stored: &mut Arc<BTreeSet<u64>>) {
    let mut note = |texture: &TextureRef| {
        if let TextureRef::Asset(identity) = texture {
            add_name(stored, *identity);
        }
    };
    match work {
        OffscreenWork::Blit { source, .. }
        | OffscreenWork::CopyTexture { source, .. }
        | OffscreenWork::CopyTextureRegion { source, .. } => note(source),
        OffscreenWork::Dispatch { bindings, .. } => {
            for (_, slot) in &bindings.properties.textures {
                note(&slot.texture);
            }
        }
        OffscreenWork::DrawMesh {
            block: Some(block), ..
        }
        | OffscreenWork::DrawMeshIndirect {
            block: Some(block), ..
        } => {
            for (_, slot) in &block.textures {
                note(&slot.texture);
            }
        }
        OffscreenWork::SetGlobal(PropertyValue::Texture(_, slot)) => note(&slot.texture),
        _ => {}
    }
}

pub(super) fn visit_work(work: &[OffscreenWork], mut visit: impl FnMut(&OffscreenWork)) {
    for record in work {
        visit(record);
    }
}

/// Finds stored assets and live or retained retired render textures named by the snapshot.
pub(super) fn texture_references(
    sections: &mut SectionReferences,
    work: &super::FrameWork<'_>,
) -> TextureReferences {
    let snapshot = work.snapshot;
    let SectionNames {
        mut stored,
        mut targets,
    } = sections.names(snapshot);
    let (temporaries, draw_meshes, inspections) =
        visit_texture_references(&snapshot.work, &mut stored, &mut targets);
    for record in work.ui.into_iter().flat_map(super::UiFrame::work) {
        note_work_assets(record, &mut stored);
    }
    crate::update_timing::Profile::detail("target_reference_checks", || {
        format!("{} {inspections}", snapshot.work.len())
    });
    let targets = targets
        .iter()
        .copied()
        .filter(|id| work.render_textures().get(*id).is_some())
        .map(ids::render_texture)
        .collect();
    TextureReferences {
        stored,
        targets,
        temporaries,
        draw_meshes,
    }
}

fn visit_texture_references(
    work: &[OffscreenWork],
    stored: &mut Arc<BTreeSet<u64>>,
    targets: &mut Arc<BTreeSet<RenderTextureId>>,
) -> (BTreeSet<TextureId>, Vec<u64>, usize) {
    let mut temporaries = BTreeSet::new();
    let mut draw_meshes = Vec::new();
    let mut allocations = super::super::script::TemporaryIds::default();
    let mut inspections = 0;
    visit_work(work, |record| {
        inspections += 1;
        record.visit_render_textures(|id| {
            add_name(targets, id);
        });
        note_work_assets(record, stored);
        match record {
            OffscreenWork::AllocateTemporary { name_id, .. } => {
                temporaries.insert(allocations.allocate(*name_id));
            }
            OffscreenWork::DrawMesh { mesh, .. }
            | OffscreenWork::DrawMeshIndirect { mesh, .. }
            | OffscreenWork::DrawMeshBatch { mesh, .. }
            | OffscreenWork::DrawSkybox { mesh, .. } => {
                draw_meshes.push(*mesh);
            }
            _ => {}
        }
    });
    (temporaries, draw_meshes, inspections)
}

impl OffscreenAdapter {
    pub(in crate::offscreen) fn collect_ready(&mut self, runtime: &ProgramRuntime) {
        // The viewer polls its device before driving content. Use its shared authority's
        // completion watermark; no second poll is needed at offer time.
        self.collections += u64::from(runtime.collect());
    }

    #[cfg(test)]
    pub(in crate::offscreen) fn collections(&self) -> u64 {
        self.collections
    }

    /// Notes that the snapshot names the meshes and textures given. A mesh that holds no storage
    /// and that the snapshot does not name is forgotten: the engine gives it again when it is
    /// named, and nothing is lost by reading it again.
    pub(super) fn stamp(&mut self, meshes: &BTreeSet<u64>, textures: &BTreeSet<u64>) {
        for identity in meshes {
            if let Some(held) = self.residency.meshes.get_mut(identity) {
                held.stored.last_named = self.epoch;
            }
        }
        for identity in textures {
            if let Some(stored) = self.residency.textures.get_mut(identity) {
                stored.last_named = self.epoch;
            }
        }
        self.residency
            .expire_unnamed_meshes(meshes, |identity| self.generated_ids.retire(identity));
    }

    pub(super) fn release_unnamed_mesh_versions(&mut self, gpu: &mut super::Gpu<'_>) {
        let versions: Vec<_> = self
            .residency
            .meshes
            .iter()
            .filter_map(|(identity, held)| {
                (is_mesh_version_identity(*identity) && held.stored.last_named < self.epoch)
                    .then_some(*identity)
            })
            .collect();
        for identity in versions {
            gpu.state.release_mesh(gpu.runtime, ids::mesh(identity));
            self.forget_mesh(identity);
        }
    }

    /// Notes that the UI read the render texture `id` since the last snapshot, as a frame naming it
    /// would: of the textures nothing names, the one read last is given back last.
    pub(crate) fn note_ui_read(&mut self, id: TextureId) {
        if let Some(named) = self.targets.get_mut(&id) {
            *named = self.epoch;
        }
    }

    /// Notes that the snapshot names the render textures given, and forgets the ones that no
    /// longer exist.
    pub(super) fn stamp_targets(
        &mut self,
        named: impl IntoIterator<Item = TextureId>,
        live: &BTreeSet<TextureId>,
    ) {
        self.targets.retain(|id, _| live.contains(id));
        for id in named {
            self.targets.insert(id, self.epoch);
        }
    }

    /// Runs `upload`, and when the budget refuses it gives back what the snapshot does not name,
    /// least recently named first, as far as the refusal asks, and runs it once more, as
    /// [`make_room_after`](Self::make_room_after) says.
    pub(super) fn with_room<T>(
        &mut self,
        state: &mut OffscreenState,
        runtime: &mut ProgramRuntime,
        notes: &mut Report,
        settling: Settling,
        mut upload: impl FnMut(&mut OffscreenState, &mut ProgramRuntime) -> Result<T, OffscreenError>,
    ) -> Result<T, OffscreenError> {
        let error = match upload(state, runtime) {
            Ok(done) => return Ok(done),
            Err(error) => error,
        };
        if !self.make_room_after(state, runtime, &error, settling, &mut notes.reclaimed) {
            return Err(error);
        }
        upload(state, runtime)
    }

    /// Gives back what the snapshot does not name, least recently named first, as far as the
    /// budget's refusal `error` asks: by the bytes it reports as required above what the budget
    /// leaves the runtime, which already takes off what the viewer holds. Returns what was given
    /// back, added to `tally` (so does a reclaim that waited for the GPU and found nothing). Says
    /// whether the refused work is worth running once more, which is the case when that gave
    /// back storage or when the budget holds fewer bytes than before (the GPU finished work
    /// between the refusal and the collection, so the refusal no longer describes the budget).
    /// Says no when `error` is not a budget refusal or nothing changed.
    pub(super) fn make_room_after(
        &mut self,
        state: &mut OffscreenState,
        runtime: &mut ProgramRuntime,
        error: &OffscreenError,
        settling: Settling,
        tally: &mut Reclaimed,
    ) -> bool {
        let Some(short) = shortfall(error) else {
            return false;
        };
        let held = runtime.live_bytes();
        let reclaimed = self.reclaim(state, runtime, short, settling);
        tally.add(reclaimed);
        reclaimed.bytes > 0 || runtime.live_bytes() < held
    }

    /// Gives back what the last snapshot did not name until the render textures of `frame` fit in
    /// the budget, or nothing more can go. `settling` says how the GPU is got to finish with what
    /// is given back: wait for it, or take only what is already done.
    pub(crate) fn make_room(
        &mut self,
        state: &mut OffscreenState,
        runtime: &mut ProgramRuntime,
        frame: &OffscreenFrame,
        settling: Settling,
    ) -> Reclaimed {
        let needed = state.new_render_texture_bytes(runtime, &frame.render_textures);
        self.make_room_for(state, runtime, needed, settling)
    }

    /// Gives back what the last snapshot did not name until `needed` bytes are free in the budget,
    /// or nothing more can go, with `settling` as for [`make_room`](Self::make_room). Call it while
    /// no frame is being recorded.
    pub(crate) fn make_room_for(
        &mut self,
        state: &mut OffscreenState,
        runtime: &mut ProgramRuntime,
        needed: u64,
        settling: Settling,
    ) -> Reclaimed {
        // Adaptation may have retired storage after the offer began. Give it back before
        // deciding whether to evict any live holdings.
        self.collect_ready(runtime);
        // Admission takes the viewer's bytes on the same device off the budget, so room is
        // counted the same way. The viewer can have grown past what was free, and that excess
        // has to be given back as well.
        let shortfall = needed
            .saturating_add(runtime.viewer_bytes())
            .saturating_add(runtime.live_bytes())
            .saturating_sub(runtime.budget().0);
        if shortfall == 0 {
            return Reclaimed::default();
        }
        self.reclaim(state, runtime, shortfall, settling)
    }

    /// Releases stored meshes and textures and render textures that the current snapshot does not
    /// name, least recently named first, until `shortfall` bytes are given back or none are left.
    /// The storage is counted in the budget until the GPU is done with it, which `settling` says
    /// how to get: wait for it, or take only what is already done.
    fn reclaim(
        &mut self,
        state: &mut OffscreenState,
        runtime: &mut ProgramRuntime,
        shortfall: u64,
        settling: Settling,
    ) -> Reclaimed {
        let mut reclaimed = Reclaimed::default();
        for (_, holding) in self.reclaim_candidates(state) {
            if reclaimed.bytes >= shortfall {
                break;
            }
            let freed = match holding {
                Holding::Texture(identity) => ids::stored_texture(identity)
                    .and_then(|id| state.release_source_texture(runtime, id)),
                Holding::Mesh(identity) => state.release_mesh(runtime, ids::mesh(identity)),
                Holding::Target(id) => state.release_render_texture(runtime, id),
            };
            let Some(bytes) = freed else { continue };
            reclaimed.bytes += bytes;
            match holding {
                Holding::Texture(identity) => {
                    self.residency.textures.remove(&identity);
                    self.residency
                        .evicted_textures
                        .note(identity, bytes, self.epoch);
                    reclaimed.textures += 1;
                }
                Holding::Mesh(identity) => {
                    self.forget_mesh(identity);
                    if !is_mesh_version_identity(identity) {
                        self.residency
                            .evicted_meshes
                            .note(identity, bytes, self.epoch);
                    }
                    reclaimed.meshes += 1;
                }
                Holding::Target(id) => {
                    self.targets.remove(&id);
                    reclaimed.targets += 1;
                }
            }
        }
        reclaimed.waits = usize::from(settling == Settling::Wait);
        settling.collect(runtime);
        self.collections += 1;
        reclaimed
    }

    fn reclaim_candidates(&self, state: &OffscreenState) -> Vec<(u64, Holding)> {
        let unnamed = |held: &mut dyn Iterator<Item = (&u64, &Stored)>, texture: bool| {
            held.filter(|(_, stored)| stored.usable && stored.last_named < self.epoch)
                .map(|(identity, stored)| {
                    let holding = if texture {
                        Holding::Texture(*identity)
                    } else {
                        Holding::Mesh(*identity)
                    };
                    (stored.last_named, holding)
                })
                .collect::<Vec<_>>()
        };
        let mut candidates = unnamed(&mut self.residency.textures.iter(), true);
        candidates.extend(unnamed(
            &mut self
                .residency
                .meshes
                .iter()
                .map(|(identity, held)| (identity, &held.stored)),
            false,
        ));
        candidates.extend(
            state
                .render_textures_held()
                .into_iter()
                .filter_map(|(id, _)| {
                    let named = self.targets.get(&id).copied().unwrap_or(0);
                    (named < self.epoch).then_some((named, Holding::Target(id)))
                }),
        );
        candidates.sort_unstable();
        candidates
    }
}
