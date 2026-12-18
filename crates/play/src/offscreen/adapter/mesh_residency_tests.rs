use std::collections::BTreeSet;
use std::path::PathBuf;

use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_gpu::test_support::test_instance;
use worldrunner_render_program::runtime::ProgramRuntime;
use worldrunner_render_program::unity::offscreen::OffscreenState;
use worldrunner_world_simulation::ComponentHandle;

use super::{Bounds, Gpu, MeshUpload, OffscreenAdapter, Settling, ids};
use crate::offscreen::adapter::{Settings, blit_mesh};
use crate::offscreen::frame::Skip;
use crate::offscreen::residency::MeshLookup;
use crate::vulkan_setup::VulkanSetup;

struct Cache {
    adapter: OffscreenAdapter,
    state: OffscreenState,
    runtime: ProgramRuntime,
}

impl Cache {
    fn new() -> Self {
        let _setup = VulkanSetup::acquire();
        let instance = test_instance();
        let device_adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the mesh residency tests need a GPU adapter");
        let (device, queue) =
            pollster::block_on(device_adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .unwrap();
        let runtime = ProgramRuntime::new(
            device,
            SubmissionAuthority::new(queue),
            AllocationBudget(64 << 20),
        );
        Self {
            adapter: OffscreenAdapter::new(PathBuf::new(), Settings::default()),
            state: OffscreenState::new(&runtime),
            runtime,
        }
    }

    fn stamp(&mut self, named: impl IntoIterator<Item = u64>) {
        self.adapter.epoch += 1;
        self.adapter
            .stamp(&named.into_iter().collect(), &BTreeSet::new());
    }

    fn note(&mut self, id: u64, generation: u64, upload: MeshUpload) {
        self.adapter.note_mesh(
            id,
            generation,
            upload,
            &mut Gpu {
                state: &mut self.state,
                runtime: &mut self.runtime,
            },
        );
    }

    fn hold(&mut self, id: u64, generation: u64) {
        let mesh = blit_mesh();
        self.state
            .set_mesh(&mut self.runtime, ids::mesh(id), &mesh)
            .unwrap();
        self.note(
            id,
            generation,
            MeshUpload::Held {
                bounds: Bounds::of_mesh(&mesh),
                sub_meshes: vec![6],
            },
        );
    }

    fn assign(&mut self, component: ComponentHandle) -> u64 {
        self.adapter.generated_ids.get_or_assign(component).unwrap()
    }

    fn assigned(&self, component: ComponentHandle) -> Option<u64> {
        self.adapter
            .generated_ids
            .by_component
            .get(&component)
            .copied()
    }
}

fn component(slot: u32) -> ComponentHandle {
    ComponentHandle::from_identity_parts(1, slot, 1).unwrap()
}

#[test]
fn empty_and_malformed_ids_retire_on_the_first_unnamed_stamp() {
    let mut cache = Cache::new();
    let [empty, malformed, promoted] = [0, 1, 2].map(component);
    let [a, b, c] = [empty, malformed, promoted].map(|owner| cache.assign(owner));
    cache.stamp([a, b, c]);
    cache.hold(a, 1);
    cache.note(a, 2, MeshUpload::NothingToDraw);
    cache.note(b, 1, MeshUpload::Malformed);
    cache.note(c, 1, MeshUpload::NothingToDraw);
    cache.hold(c, 2);

    cache.stamp([a, b, c]);
    let meshes = MeshLookup::Resident(&cache.adapter.residency);
    assert_eq!(meshes.submeshes_for_draw(a), Err(Skip::EmptyMesh));
    assert_eq!(meshes.submeshes_for_draw(b), Err(Skip::MeshUnavailable));
    assert_eq!(meshes.bounds(a), None);
    assert_eq!(meshes.submeshes_for_draw(c), Ok([6].as_slice()));
    assert_eq!(cache.assigned(empty), Some(a));
    assert_eq!(cache.assigned(malformed), Some(b));
    assert_eq!(
        cache.state.release_mesh(&mut cache.runtime, ids::mesh(a)),
        None
    );

    cache.stamp([]);
    assert_eq!(cache.adapter.mesh_metadata_counts(), (1, 1, 1));
    assert_eq!(cache.assigned(empty), None, "empty id survived expiry");
    assert_eq!(
        cache.assigned(malformed),
        None,
        "malformed id survived expiry"
    );
    assert_eq!(cache.assigned(promoted), Some(c));
    assert!(cache.assign(empty) > c);
}

#[test]
fn refused_mesh_ids_retire_before_the_next_upload() {
    let mut cache = Cache::new();
    for (slot, resident) in [(0, false), (1, true)] {
        let owner = component(slot);
        let id = cache.assign(owner);
        cache.stamp([id]);
        if resident {
            cache.hold(id, 1);
        }
        cache.note(id, 2, MeshUpload::Refused);
        assert_eq!(cache.adapter.mesh_metadata_counts(), (0, 0, 0));
        assert_eq!(cache.assigned(owner), None, "refused id survived removal");
        assert!(cache.assign(owner) > id);
    }
}

#[test]
fn lru_eviction_retires_only_the_evicted_id_immediately() {
    let mut cache = Cache::new();
    let [recent, older] = [0, 1].map(component);
    let [a, b] = [recent, older].map(|owner| cache.assign(owner));
    cache.stamp([a, b]);
    cache.hold(a, 1);
    cache.hold(b, 1);
    cache.stamp([a]);
    cache.stamp([]);

    let needed = cache.runtime.budget().0 - cache.runtime.live_bytes() + 1;
    let reclaimed =
        cache
            .adapter
            .make_room_for(&mut cache.state, &mut cache.runtime, needed, Settling::Wait);
    assert_eq!(reclaimed.meshes, 1);
    assert_eq!(cache.adapter.mesh_metadata_counts(), (1, 1, 1));
    assert_eq!(cache.assigned(recent), Some(a));
    assert_eq!(cache.assigned(older), None, "evicted id survived reclaim");
    assert!(cache.assign(older) > b);
}
