use std::sync::Arc;

use worldrunner_render_program::ids::{MeshId, RendererId, TextureId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::frame::Renderer;

use super::{OffscreenFrame, Record, probe_records};

#[test]
fn per_record_isolation_does_not_clone_the_renderer_table() {
    const COUNT: usize = 2000;
    let mut frame = OffscreenFrame {
        renderers: (1..=COUNT as u64)
            .map(|id| {
                (
                    RendererId(id),
                    Renderer {
                        mesh: MeshId(id),
                        materials: Arc::default(),
                        layer: 0,
                        block: PropertyLayer::default(),
                        slot_blocks: std::collections::BTreeMap::new(),
                        per_draw: PropertyLayer::default(),
                    },
                )
            })
            .collect(),
        records: (1..=COUNT as u64)
            .map(|id| Record::Blit {
                source: TextureId(id),
                target: TextureId(id + 1),
                material: None,
                pass: 0,
            })
            .collect(),
        ..OffscreenFrame::default()
    };
    Renderer::take_clone_count();
    let mut probed = 0usize;
    probe_records(&mut frame, |part, _| {
        assert_eq!(part.records.len(), 1);
        probed += 1;
        probed.is_multiple_of(2)
    });
    let clones = Renderer::take_clone_count();
    assert_eq!(probed, COUNT);
    assert_eq!(frame.records.len(), COUNT / 2);
    assert!(
        clones <= COUNT,
        "{clones} renderer clones for {probed} probes"
    );
    println!("{clones} renderer clones for {probed} probes");
}
