use super::*;
use crate::graphics::snapshot_wire::{self as wire, DeltaEntry, DeltaFrame, SnapshotCache};

#[derive(Default)]
struct Chain {
    cache: SnapshotCache,
    base: Option<SectionRevisions>,
}

impl Chain {
    fn step(&mut self, scene: &mut Scene, panel: MaterialId) -> (GraphicsSnapshot, DeltaFrame) {
        scene.queue();
        let frozen = GraphicsSnapshot::take_revisioned(&mut scene.world, [panel]).unwrap();
        let full = wire::decode(&wire::encode(&frozen.snapshot).unwrap()).unwrap();
        let serial = self.cache.serial();
        let base = self.base.as_ref().map(|revisions| (serial, revisions));
        let bytes = wire::encode_take(&frozen, serial + 1, base).unwrap();
        let frame = DeltaFrame::decode(&bytes).unwrap();
        let snapshot = self.cache.apply(&bytes).unwrap();
        assert_eq!(self.cache.serial(), serial + 1);
        assert_eq!(snapshot, full);
        for entry in &frame.entries {
            let (tag, revision) = match *entry {
                DeltaEntry::Full { tag, revision, .. } | DeltaEntry::Same { tag, revision } => {
                    (tag, revision)
                }
            };
            assert_eq!(self.cache.revision(tag), Some(revision));
        }
        self.base = Some(frozen.revisions);
        (snapshot, frame)
    }
}

#[test]
fn steady_camera_takes_reuse_empty_batch_and_list_sections() {
    let mut scene = Scene::new();
    let panel = scene.material;
    let mut chain = Chain::default();
    chain.step(&mut scene, panel);
    let (_, frame) = chain.step(&mut scene, panel);
    let full: Vec<_> = frame
        .entries
        .iter()
        .filter_map(|entry| match entry {
            DeltaEntry::Full { tag, .. } => Some(*tag),
            DeltaEntry::Same { .. } => None,
        })
        .collect();
    assert_eq!(full.len(), 4, "steady frame full sections: {full:?}");
    assert_eq!(frame.entries.len() - full.len(), 18);
    for tag in [*b"BATC", *b"BFLG", *b"BLST", *b"BLYR", *b"BSPL", *b"LIST"] {
        assert!(
            !full.contains(&tag),
            "unchanged empty section {tag:?} was full: {full:?}"
        );
    }
}

#[test]
fn delta_chain_matches_full_with_zero_unchanged_material_and_renderer_payloads() {
    let mut scene = Scene::new();
    let first_object = object(&mut scene.world);
    renderer(&mut scene.world, first_object, scene.material);
    let shader = scene.world.material(scene.material).unwrap().shader;
    let panel = scene.world.create_material(shader).unwrap();
    let mut chain = Chain::default();
    let (first, _) = chain.step(&mut scene, panel);
    wire::payload_counts::take();
    let (same, frame) = chain.step(&mut scene, panel);
    assert_eq!(wire::payload_counts::take(), [0, 0]);
    assert_eq!(heavy_payloads(&frame), 0);
    assert!(first.materials.ptr_eq(&same.materials));
    assert!(first.renderers.ptr_eq(&same.renderers));

    scene.change_material();
    let (edited, frame) = chain.step(&mut scene, panel);
    assert_eq!(heavy_payloads(&frame), 1);
    assert_eq!(wire::payload_counts::take(), [1, 1]);
    assert_ne!(edited.materials, first.materials);
    scene
        .world
        .edit_material(
            panel,
            MaterialEdit::Property(PropertyValue::Float("_Panel".into(), 3.0)),
        )
        .unwrap();
    let (edited_panel, frame) = chain.step(&mut scene, panel);
    assert_eq!(heavy_payloads(&frame), 1);
    assert_ne!(edited_panel.materials, edited.materials);

    let other = object(&mut scene.world);
    renderer(&mut scene.world, other, scene.material);
    assert_eq!(chain.step(&mut scene, panel).0.renderers.len(), 2);
    scene.world.destroy_object(first_object).unwrap();
    assert_eq!(chain.step(&mut scene, panel).0.renderers.len(), 1);

    let extra = texture(&mut scene.world);
    assert!(
        chain
            .step(&mut scene, panel)
            .0
            .render_textures
            .contains_key(&extra)
    );
    scene.world.destroy_render_texture(extra).unwrap();
    assert!(
        !chain
            .step(&mut scene, panel)
            .0
            .render_textures
            .contains_key(&extra)
    );

    scene = Scene::new();
    chain.base = None;
    let (reset, frame) = chain.step(&mut scene, panel);
    assert_eq!(frame.base_serial, 0);
    assert!(reset.renderers.is_empty());
}

fn heavy_payloads(frame: &DeltaFrame) -> usize {
    frame.entries.iter().filter(|entry| {
        matches!(entry, DeltaEntry::Full { tag, .. } if matches!(tag, b"MATL" | b"REND"))
    }).count()
}

#[test]
fn idle_ui_delta_delivers_edited_and_removed_globals() {
    let mut scene = Scene::new();
    let panel = scene.material;
    let mut cache = SnapshotCache::default();
    let mut base = None;
    for (write, expected) in [
        (Some(3.), Some(3.)),
        (Some(7.), Some(7.)),
        (None, Some(7.)),
        (None, None),
        (None, Some(7.)),
    ] {
        if let Some(value) = write {
            scene
                .world
                .set_global_property(PropertyValue::Float("_Gain".into(), value))
                .unwrap();
        }
        let ids = expected.map(|_| panel);
        let take = GraphicsSnapshot::take_revisioned(&mut scene.world, ids).unwrap();
        assert!(take.snapshot.work.is_empty());
        let serial = cache.serial();
        let bytes =
            wire::encode_take(&take, serial + 1, base.as_ref().map(|r| (serial, r))).unwrap();
        let decoded = cache.apply(&bytes).unwrap();
        assert_eq!(
            decoded
                .global
                .as_ref()
                .and_then(|g| g.properties.float("_Gain")),
            expected,
            "idle UI delta {}",
            serial + 1
        );
        assert_eq!(decoded, take.snapshot);
        if serial == 2 {
            assert_eq!(
                take.revisions.for_tag(*b"GLOB"),
                base.unwrap().for_tag(*b"GLOB"),
                "unchanged idle globals"
            );
        }
        base = Some(take.revisions);
    }
}
