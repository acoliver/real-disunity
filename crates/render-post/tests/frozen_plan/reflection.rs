//! Frozen scene-color resolve needs all opaque entries, even color-only ones that publish no
//! reflection inputs. A resolve to a separate diagnostic target still follows its own producers.
use super::*;

const OPAQUE: PassEntry = PassEntry::new(PassSlot::Opaque);
const OPAQUE_TAIL: PassEntry = PassEntry::nth(PassSlot::Opaque, 1);
const RESOLVE: PassEntry = PassEntry::new(PassSlot::ReflectionResolve);
const ALPHA: PassEntry = PassEntry::STOCK_MESH_ALPHA;

fn encode_reflection(entries: [PassEntry; 4], diagnostic: bool) -> Outcome {
    let mut rig = Rig::new();
    let (scene, scene_view) = rig.colour("scene color");
    let (radiance, radiance_view) = rig.colour(REFLECTION_RADIANCE);
    let (probe, probe_view) = rig.colour("diagnostic color");
    let load = AttachmentDeclaration {
        load: AttachmentLoad::Load,
        ..scene.clone()
    };
    let passes = entries.map(|entry| {
        let color = match entry {
            OPAQUE => &scene,
            RESOLVE if diagnostic => &probe,
            _ => &load,
        };
        pass(entry, color)
    });
    let reads = [radiance.resource];
    let declaration = drawing(&entries.map(|entry| {
        let reads = if entry == RESOLVE { &reads[..] } else { &[] };
        (entry, reads)
    }));
    let views = [
        scene_view,
        radiance_view.with_retained_contents(),
        probe_view,
    ];
    rig.encode(&passes, &views, declaration)
}

#[test]
fn scene_color_reflection_resolve_between_opaque_entries_is_refused() {
    let outcome = encode_reflection([OPAQUE, RESOLVE, OPAQUE_TAIL, ALPHA], false);
    refused(
        &outcome,
        FrameError::StockOrder {
            pass: RESOLVE,
            needs: OPAQUE_TAIL,
        },
    );
}

#[test]
fn scene_color_reflection_resolve_after_all_opaque_and_before_stock_alpha_submits() {
    let entries = [OPAQUE, OPAQUE_TAIL, RESOLVE, ALPHA];
    let outcome = encode_reflection(entries, false);
    outcome.result.unwrap();
    assert_eq!(outcome.prepared, 1);
    assert_eq!(outcome.draws, entries);
}

#[test]
fn diagnostic_reflection_resolve_between_opaque_entries_submits() {
    let entries = [OPAQUE, RESOLVE, OPAQUE_TAIL, ALPHA];
    let outcome = encode_reflection(entries, true);
    outcome.result.unwrap();
    assert_eq!(outcome.prepared, 1);
    assert_eq!(outcome.draws, entries);
}
