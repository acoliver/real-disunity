use super::*;
use crate::retained::resource_edits::PreparedEdit;
use crate::retained::resource_edits::tests::{
    append, combined, material_on, mesh, object, texture,
};
use crate::{ObjectId, RetainedHost, RetainedUpdate};
use worldrunner_render_scene::draw::{PreparedAppend, ResourceBase};

struct Fixture {
    context: GpuContext,
    host: RetainedHost,
    resident: Resident,
    streaming: super::super::readiness::Streaming,
    target: OffscreenTarget,
}

impl Fixture {
    fn new(shadows: Option<DirectionalShadowSettings>) -> Self {
        let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
        let resident = Resident::new(&context, &source(), shadows, crate::tests::CLAMP).unwrap();
        let target = OffscreenTarget::new(
            context.device(),
            Viewport {
                width: 64,
                height: 64,
            },
        )
        .unwrap();
        Self {
            host: RetainedHost::new(source(), crate::tests::options()).unwrap(),
            resident,
            streaming: super::super::readiness::Streaming::new(shadows, crate::tests::CLAMP),
            target,
            context,
        }
    }

    fn apply(&mut self, update: RetainedUpdate) {
        self.host.apply(update).unwrap();
        publish(
            &self.context,
            &mut self.streaming,
            &mut self.resident,
            &mut self.host,
        );
    }

    fn frame(&mut self) -> RgbaImage {
        frame(&mut self.resident, &self.context, &mut self.target)
    }

    /// The frame of a resident built from scratch for the scene the host now holds.
    fn rebuilt_frame(&mut self, shadows: Option<DirectionalShadowSettings>) -> RgbaImage {
        let objects = self.host.objects().map(|(_, object)| object).collect();
        let scene = scene_with_objects(self.host.scene(), objects);
        let mut fresh = Resident::new(&self.context, &scene, shadows, crate::tests::CLAMP).unwrap();
        frame(&mut fresh, &self.context, &mut self.target)
    }
}

fn shadow_coverage(resident: &Resident) -> usize {
    match resident {
        Resident::Shadowed(scene) => scene.shadow_view_stats().drawn_per_lod.iter().sum(),
        Resident::Plain(_) => panic!("shadow coverage requires a shadowed resident"),
    }
}
pub(super) fn camera_coverage(image: &RgbaImage) -> usize {
    image
        .pixels
        .chunks_exact(4)
        .filter(|pixel| pixel[..3] != [0, 0, 0])
        .count()
}

#[test]
fn rendered_visibility_covers_camera_and_shadow_views() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::new(Some(shadow_settings()));
    let visible = fixture.frame();
    assert!(camera_coverage(&visible) > 0);
    assert!(shadow_coverage(&fixture.resident) > 0);

    fixture.apply(RetainedUpdate::Objects(vec![
        crate::SceneObjectEdit::SetVisible {
            id: ObjectId(0),
            visible: false,
        },
    ]));
    let hidden = fixture.frame();
    assert_eq!(camera_coverage(&hidden), 0);
    assert_eq!(shadow_coverage(&fixture.resident), 0);

    fixture.apply(RetainedUpdate::Objects(vec![
        crate::SceneObjectEdit::SetVisible {
            id: ObjectId(0),
            visible: true,
        },
    ]));
    let shown = fixture.frame();
    assert!(camera_coverage(&shown) > 0);
    assert!(shadow_coverage(&fixture.resident) > 0);

    fixture.apply(RetainedUpdate::Replace {
        id: ObjectId(0),
        object: fixture
            .host
            .object(ObjectId(0))
            .unwrap()
            .with_shadow_only(true),
    });
    let shadow_only = fixture.frame();
    assert_eq!(camera_coverage(&shadow_only), 0);
    assert!(shadow_coverage(&fixture.resident) > 0);

    fixture.apply(RetainedUpdate::Objects(vec![
        crate::SceneObjectEdit::SetVisible {
            id: ObjectId(0),
            visible: false,
        },
    ]));
    let hidden_shadow_only = fixture.frame();
    assert_eq!(camera_coverage(&hidden_shadow_only), 0);
    assert_eq!(shadow_coverage(&fixture.resident), 0);

    fixture.apply(RetainedUpdate::Objects(vec![
        crate::SceneObjectEdit::SetVisible {
            id: ObjectId(0),
            visible: true,
        },
    ]));
    let restored_shadow_only = fixture.frame();
    assert_eq!(camera_coverage(&restored_shadow_only), 0);
    assert!(shadow_coverage(&fixture.resident) > 0);
}

fn both_residents() -> [Option<DirectionalShadowSettings>; 2] {
    [None, Some(shadow_settings())]
}

#[test]
fn a_frame_after_an_append_matches_a_frame_after_the_full_replacement() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for shadows in both_residents() {
        let mut fixture = Fixture::new(shadows);
        let before = fixture.frame();
        fixture.apply(RetainedUpdate::AppendResources(append()));
        fixture.apply(RetainedUpdate::Add {
            id: ObjectId(1),
            object: object(1, 1),
        });
        let appended = fixture.frame();
        assert_ne!(appended, before);
        assert_eq!(appended, fixture.rebuilt_frame(shadows));
        assert_eq!(
            fixture.resident.scene_mut().resource_base(),
            ResourceBase {
                textures: 2,
                materials: 2,
                meshes: 3
            }
        );
    }
}

#[test]
fn rebuilt_resident_restores_hidden_visibility() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::new(None);
    fixture.apply(RetainedUpdate::Objects(vec![
        crate::SceneObjectEdit::SetVisible {
            id: ObjectId(0),
            visible: false,
        },
    ]));
    let old_residents = fixture.streaming.retired.len();
    fixture.apply(RetainedUpdate::Resources {
        resources: fixture.host.scene().resources().clone(),
        meshes: fixture.host.scene().geometry().meshes().to_vec(),
    });
    assert_eq!(fixture.streaming.retired.len(), old_residents + 1);
    let new_handle = fixture
        .resident
        .scene_mut()
        .instance_handles()
        .next()
        .unwrap();
    assert!(!fixture.resident.scene_mut().instance(new_handle).unwrap().1);

    fixture.apply(RetainedUpdate::Objects(vec![
        crate::SceneObjectEdit::SetVisible {
            id: ObjectId(0),
            visible: true,
        },
    ]));
    assert!(fixture.resident.scene_mut().instance(new_handle).unwrap().1);
}

#[test]
fn mesh_and_material_replacements_keep_hidden_gpu_instance() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::new(None);
    fixture.apply(RetainedUpdate::Objects(vec![
        crate::SceneObjectEdit::SetVisible {
            id: ObjectId(0),
            visible: false,
        },
    ]));
    fixture.apply(RetainedUpdate::ReplaceMesh {
        handle: worldrunner_render_plan::MeshHandle::from_raw(0),
        mesh: mesh(300),
    });
    let handle = fixture
        .resident
        .scene_mut()
        .instance_handles()
        .next()
        .unwrap();
    assert!(!fixture.resident.scene_mut().instance(handle).unwrap().1);

    let mut materials = fixture.host.scene().resources().materials().to_vec();
    materials[0] = material_on(1);
    let mut textures = fixture.host.scene().resources().textures().to_vec();
    textures.push(texture(120));
    let resources = worldrunner_render_plan::SceneResources::new(textures, materials).unwrap();
    fixture.apply(RetainedUpdate::Resources {
        resources,
        meshes: fixture.host.scene().geometry().meshes().to_vec(),
    });
    let handle = fixture
        .resident
        .scene_mut()
        .instance_handles()
        .next()
        .unwrap();
    assert!(!fixture.resident.scene_mut().instance(handle).unwrap().1);
}

#[test]
fn an_append_that_changes_no_object_leaves_the_frame_alone() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::new(None);
    let before = fixture.frame();
    fixture.apply(RetainedUpdate::AppendResources(append()));
    assert_eq!(fixture.frame(), before);
}

#[test]
fn later_appends_may_use_earlier_items_and_edit_objects_in_the_same_frame() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for shadows in both_residents() {
        let mut fixture = Fixture::new(shadows);
        fixture.apply(RetainedUpdate::AppendResources(append()));
        fixture
            .host
            .apply(RetainedUpdate::AppendResources(
                worldrunner_render_plan::SceneAppend {
                    textures: vec![texture(90)],
                    materials: vec![material_on(2), material_on(1)],
                    meshes: vec![mesh(120)],
                },
            ))
            .unwrap();
        fixture
            .host
            .apply(RetainedUpdate::Objects(vec![
                crate::SceneObjectEdit::Add {
                    id: ObjectId(1),
                    object: object(2, 1),
                },
                crate::SceneObjectEdit::Add {
                    id: ObjectId(2),
                    object: object(3, 3),
                },
            ]))
            .unwrap();
        publish(
            &fixture.context,
            &mut fixture.streaming,
            &mut fixture.resident,
            &mut fixture.host,
        );
        assert_eq!(fixture.frame(), fixture.rebuilt_frame(shadows));
    }
}

#[test]
fn replacing_a_mesh_changes_the_next_frame_to_the_rebuilt_one() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for shadows in both_residents() {
        let mut fixture = Fixture::new(shadows);
        let before = fixture.frame();
        let handles: Vec<_> = fixture.resident.scene_mut().instance_handles().collect();
        fixture.apply(RetainedUpdate::ReplaceMesh {
            handle: worldrunner_render_plan::MeshHandle::from_raw(0),
            mesh: mesh(300),
        });
        let replaced = fixture.frame();
        assert_ne!(replaced, before);
        assert_eq!(replaced, fixture.rebuilt_frame(shadows));
        assert_eq!(
            fixture
                .resident
                .scene_mut()
                .instance_handles()
                .collect::<Vec<_>>(),
            handles
        );
    }
}

#[test]
fn replacing_a_texture_changes_the_next_frame_to_the_rebuilt_one() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for shadows in both_residents() {
        let mut fixture = Fixture::new(shadows);
        let before = fixture.frame();
        fixture.apply(RetainedUpdate::ReplaceTexture {
            handle: worldrunner_render_plan::TextureHandle::from_raw(0),
            texture: texture(120),
        });
        let replaced = fixture.frame();
        assert_ne!(replaced, before);
        assert_eq!(replaced, fixture.rebuilt_frame(shadows));
    }
}

#[test]
fn an_append_counts_only_its_own_bytes_as_uploaded() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::new(None);
    let initial = fixture.resident.scene_mut().take_statistics();
    assert_eq!(
        initial.textures.uploaded_bytes,
        initial.textures.resident_bytes
    );
    fixture.apply(RetainedUpdate::AppendResources(append()));
    let appended = fixture.resident.scene_mut().take_statistics();
    let full = Resident::new(
        &fixture.context,
        &combined(&source(), &append()),
        None,
        crate::tests::CLAMP,
    )
    .unwrap()
    .scene_mut()
    .take_statistics();
    assert_eq!(
        appended.textures.resident_bytes,
        full.textures.resident_bytes
    );
    assert_eq!(
        appended.mesh_buffers.resident_bytes,
        full.mesh_buffers.resident_bytes
    );
    assert_eq!(
        appended.textures.uploaded_bytes,
        full.textures.resident_bytes - initial.textures.resident_bytes
    );
    assert_eq!(
        appended.mesh_buffers.uploaded_bytes,
        full.mesh_buffers.resident_bytes - initial.mesh_buffers.resident_bytes
    );
    assert_eq!(
        fixture
            .resident
            .scene_mut()
            .take_statistics()
            .textures
            .uploaded_bytes,
        0
    );
}

pub(super) fn large_texture() -> worldrunner_render_plan::SceneTexture {
    worldrunner_render_plan::SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 1024,
        height: 1024,
        mips: 1,
        bytes: vec![7; 1024 * 1024 * 4].into(),
    }
}

fn presentation(context: &GpuContext) -> crate::presentation::Presentation {
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let policy = crate::presentation::PresentationPolicy {
        game: crate::GameRendering::default(),
        receiver_gradients:
            worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
        presentation_cap_bytes: None,
        capture_pool: crate::CapturePoolPolicy::default(),
        recipes: false,
    };
    crate::presentation::Presentation::new(
        context,
        COLOR,
        [size, size],
        crate::tests::CLAMP,
        None,
        &policy,
    )
    .unwrap()
}

#[test]
fn an_append_over_the_census_capacity_fails_and_changes_nothing() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::new(None);
    let mut presentation = presentation(&fixture.context);
    fixture.host.stage_render();
    fixture
        .streaming
        .publish(
            &fixture.context,
            &mut fixture.resident,
            &mut presentation,
            &mut fixture.host.render,
            None,
        )
        .unwrap();
    fixture.host.apply_render_effects();
    let before = fixture.frame();
    fixture.context.submission().census().set_capacity(1);
    let base = fixture.resident.scene_mut().resource_base();
    fixture
        .host
        .apply(RetainedUpdate::AppendResources(
            worldrunner_render_plan::SceneAppend {
                textures: vec![large_texture()],
                materials: vec![material_on(1)],
                meshes: Vec::new(),
            },
        ))
        .unwrap();
    fixture.host.stage_render();
    let error = fixture
        .streaming
        .publish(
            &fixture.context,
            &mut fixture.resident,
            &mut presentation,
            &mut fixture.host.render,
            None,
        )
        .unwrap_err();
    fixture.host.apply_render_effects();
    assert!(
        matches!(
            error,
            crate::ViewerError::Draw(worldrunner_render_scene::draw::DrawError::Memory(
                ref refusal
            )) if refusal.class == worldrunner_render_gpu::census::ResourceClass::Mesh
                && refusal.bytes > refusal.free
        ),
        "{error}"
    );
    assert_eq!(fixture.resident.scene_mut().resource_base(), base);
    assert_eq!(fixture.frame(), before);
}

#[test]
fn an_append_inside_the_census_capacity_is_admitted() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::new(None);
    let mut presentation = presentation(&fixture.context);
    fixture
        .host
        .apply(RetainedUpdate::AppendResources(
            worldrunner_render_plan::SceneAppend {
                textures: vec![large_texture()],
                materials: vec![material_on(1)],
                meshes: Vec::new(),
            },
        ))
        .unwrap();
    fixture.host.stage_render();
    fixture
        .streaming
        .publish(
            &fixture.context,
            &mut fixture.resident,
            &mut presentation,
            &mut fixture.host.render,
            None,
        )
        .unwrap();
    fixture.host.apply_render_effects();
    assert_eq!(fixture.resident.scene_mut().resource_base().textures, 2);
}

fn windowless_host() -> (RetainedHost, Renderer) {
    let mut host = RetainedHost::new(source(), crate::tests::options()).unwrap();
    let renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    (host, renderer)
}

#[test]
fn the_edit_after_a_resource_edit_publishes_in_the_same_frame() {
    let (mut host, mut renderer) = windowless_host();
    host.apply(RetainedUpdate::AppendResources(append()))
        .unwrap();
    host.apply(RetainedUpdate::Add {
        id: ObjectId(1),
        object: object(1, 1),
    })
    .unwrap();
    host.apply(RetainedUpdate::Add {
        id: ObjectId(2),
        object: object(2, 1),
    })
    .unwrap();
    assert_eq!(host.accepted_generation(), 3);
    host.publish_with(&mut renderer).unwrap();
    assert_eq!(
        host.ready_generation(),
        3,
        "the append and both objects after it"
    );
}

/// Renders until a frame is submitted.
fn render_frame(host: &mut RetainedHost, renderer: &mut Renderer) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
    while renderer.render_retained(host).unwrap().is_none() {
        renderer.poll().unwrap();
        assert!(std::time::Instant::now() < deadline, "frame timed out");
        std::thread::yield_now();
    }
}

/// Queues a full resource rebuild whose prepared scene is already delivered.
fn prepared_rebuild(host: &mut RetainedHost) {
    let scene = host.scene().clone();
    host.apply(RetainedUpdate::Resources {
        resources: scene.resources().clone(),
        meshes: scene.geometry().meshes().to_vec(),
    })
    .unwrap();
    let prepared = worldrunner_render_scene::draw::PreparedScene::new(host.scene()).unwrap();
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    send.send(Ok(prepared)).unwrap();
    host.stage_render();
    host.render.readiness.queue.back_mut().unwrap().scene = Some(receive);
}

#[test]
fn two_rebuilds_published_in_one_frame_report_both_uploads() {
    let (mut host, mut renderer) = windowless_host();
    render_frame(&mut host, &mut renderer);
    let baseline = renderer.take_statistics();
    let texture_bytes = baseline.textures.resident_bytes;
    let mesh_bytes = baseline.mesh_buffers.resident_bytes;
    assert!(texture_bytes > 0 && mesh_bytes > 0);
    prepared_rebuild(&mut host);
    prepared_rebuild(&mut host);
    render_frame(&mut host, &mut renderer);
    assert_eq!(host.ready_generation(), host.accepted_generation());
    // A capture of the frame freezes the statistics without consuming them, so the ordinary
    // take still reports the carried uploads exactly once.
    let frozen = renderer.scene_statistics();
    assert_eq!(frozen.textures.uploaded_bytes, 2 * texture_bytes);
    assert_eq!(renderer.scene_statistics(), frozen);
    let both = renderer.take_statistics();
    assert_eq!(both, frozen);
    assert_eq!(both.textures.uploaded_bytes, 2 * texture_bytes);
    assert_eq!(both.mesh_buffers.uploaded_bytes, 2 * mesh_bytes);
    assert_eq!(both.textures.resident_bytes, texture_bytes);
    assert_eq!(renderer.take_statistics().textures.uploaded_bytes, 0);
}

#[test]
fn every_ready_object_edit_publishes_in_one_frame() {
    let (mut host, mut renderer) = windowless_host();
    for id in 1..=2 {
        host.apply(RetainedUpdate::Add {
            id: ObjectId(id),
            object: object(0, 0),
        })
        .unwrap();
    }
    host.publish_with(&mut renderer).unwrap();
    assert_eq!(host.ready_generation(), 2);
}

#[test]
fn a_driver_sending_two_updates_a_frame_never_meets_back_pressure() {
    let (mut host, mut renderer) = windowless_host();
    for frame in 0..100u64 {
        for id in [2 * frame + 1, 2 * frame + 2] {
            host.apply(RetainedUpdate::Add {
                id: ObjectId(id),
                object: object(0, 0),
            })
            .unwrap();
        }
        // Publishing without a frame leaves main its effects to apply.
        host.publish_with(&mut renderer).unwrap();
        assert_eq!(host.ready_generation(), host.accepted_generation());
    }
}

/// A square of half extent `half` centred at `shift` millimetres east and `height` above the
/// ground, so the mesh's own bounds decide where objects using it are visible.
fn placed_mesh(shift: i64, half: i64, height: i64) -> worldrunner_render_plan::SceneMesh {
    use worldrunner_render_plan::{SceneMesh, SceneMeshLod, SceneVertex};
    let corners = [[-half, -half], [half, -half], [half, half], [-half, half]];
    let vertices = corners
        .into_iter()
        .map(|[x, y]| SceneVertex {
            tangent_micro: None,
            position_millimeters: [shift + x, y, height],
            normal_micro: [0, 0, 1_000_000],
            texcoord_micro: [0, 0],
        })
        .collect();
    SceneMesh::new(vec![
        SceneMeshLod::new(0, vertices, vec![0, 1, 2, 0, 2, 3], None).unwrap(),
    ])
    .unwrap()
}

fn object_at(x: i64, mesh: u32) -> worldrunner_render_plan::SceneObject {
    let placed = object(mesh, 0);
    worldrunner_render_plan::SceneObject::new(
        worldrunner_render_plan::SceneTransform {
            position_millimeters: [x, 0, 0],
            ..*placed.transform()
        },
        placed.mesh(),
        placed.material(),
    )
}

#[test]
fn a_replaced_mesh_is_culled_and_drawn_by_its_new_bounds() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for shadows in both_residents() {
        let mut fixture = Fixture::new(shadows);
        fixture.apply(RetainedUpdate::Add {
            id: ObjectId(1),
            object: object_at(-50_000, 0),
        });
        let before = fixture.frame();
        fixture.apply(RetainedUpdate::ReplaceMesh {
            handle: worldrunner_render_plan::MeshHandle::from_raw(0),
            mesh: placed_mesh(50_000, 600, 0),
        });
        let replaced = fixture.frame();
        assert_ne!(replaced, before);
        assert_eq!(replaced, fixture.rebuilt_frame(shadows));
    }
}

#[test]
fn a_replaced_mesh_casts_its_new_shadow() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let shadows = Some(shadow_settings());
    let mut fixture = Fixture::new(shadows);
    let before = fixture.frame();
    fixture.apply(RetainedUpdate::ReplaceMesh {
        handle: worldrunner_render_plan::MeshHandle::from_raw(0),
        mesh: placed_mesh(0, 1_500, 1_500),
    });
    let replaced = fixture.frame();
    assert_ne!(replaced, before);
    assert_eq!(replaced, fixture.rebuilt_frame(shadows));
}

#[test]
fn an_append_prepared_for_other_tables_is_refused_and_changes_nothing() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::new(None);
    fixture.resident = Resident::new(
        &fixture.context,
        &combined(&source(), &append()),
        None,
        crate::tests::CLAMP,
    )
    .unwrap();
    let base = fixture.resident.scene_mut().resource_base();
    fixture
        .host
        .apply(RetainedUpdate::AppendResources(append()))
        .unwrap();
    let mut presentation = crate::presentation::fixtures::presentation(
        &fixture.context,
        COLOR,
        Viewport {
            width: 64,
            height: 64,
        },
    );
    fixture.host.stage_render();
    let error = fixture
        .streaming
        .publish(
            &fixture.context,
            &mut fixture.resident,
            &mut presentation,
            &mut fixture.host.render,
            None,
        )
        .unwrap_err();
    fixture.host.apply_render_effects();
    assert!(
        matches!(
            error,
            crate::ViewerError::Draw(worldrunner_render_scene::draw::DrawError::NeedsRebuild {
                item: "append",
                ..
            })
        ),
        "{error}"
    );
    assert_eq!(fixture.resident.scene_mut().resource_base(), base);
}

#[test]
fn an_unsupported_prepared_edit_remains_pending() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let source = source();
    let mut resident = Resident::new(&context, &source, None, crate::tests::CLAMP).unwrap();
    let mut append = append();
    let mut bytes = vec![0; 156];
    bytes[..4].copy_from_slice(b"DDS ");
    bytes[4..8].copy_from_slice(&124u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&4u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&4u32.to_le_bytes());
    bytes[76..80].copy_from_slice(&32u32.to_le_bytes());
    bytes[84..88].copy_from_slice(b"DX10");
    bytes[128..132].copy_from_slice(&72u32.to_le_bytes());
    bytes[132..136].copy_from_slice(&3u32.to_le_bytes());
    bytes[140..144].copy_from_slice(&1u32.to_le_bytes());
    append.textures[0] = SceneTexture::Encoded {
        encoding: TextureEncoding::DdsContainer,
        color_space: TextureColorSpace::Srgb,
        bytes: bytes.into(),
    };
    let prepared = PreparedAppend::new(
        ResourceBase {
            textures: source.resources().textures().len(),
            materials: source.resources().materials().len(),
            meshes: source.geometry().meshes().len(),
        },
        &append,
    )
    .unwrap();
    assert!(
        prepared
            .required_features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
    );
    let update = RetainedUpdate::AppendResources(append);
    let mut pending = Some(PreparedEdit::Append(prepared));
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let mut presentation = crate::presentation::fixtures::presentation(&context, COLOR, size);
    let result =
        super::super::resource_edit::admit(&context, &mut presentation, pending.as_ref().unwrap())
            .and_then(|reservation| {
                super::super::resource_edit::publish_admitted(
                    &context,
                    &mut resident,
                    &mut pending,
                    &update,
                    reservation,
                )
            });

    assert!(matches!(
        result,
        Err(crate::ViewerError::UnsupportedScene(_))
    ));
    assert!(pending.is_some());
}
mod batches;
