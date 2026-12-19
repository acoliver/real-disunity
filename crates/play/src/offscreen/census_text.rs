//! The text of the report's census keys.
//!
//! The mapper counts each skipped record, left-out renderer and render texture of every update.
//! Their keys are `kind: reason` lines drawn from a small set, so each text is built once per
//! thread and later updates count under the text already built. The lines read exactly as the
//! formats below give them.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

#[cfg(test)]
use std::cell::Cell;

use super::frame::{RendererSkip, Skip};

#[cfg(test)]
thread_local! {
    static FORMATTED: Cell<usize> = const { Cell::new(0) };
}

thread_local! {
    static TEXTS: RefCell<Texts> = RefCell::new(Texts::default());
}

/// Every text built so far. The set of keys is bounded by the record kinds, the skip reasons, the
/// graphics formats and the names of the globals a world holds, so the texts live as long as the
/// thread.
#[derive(Default)]
struct Texts {
    skipped: BTreeMap<(&'static str, Skip), &'static str>,
    renderers: BTreeMap<RendererSkip, &'static str>,
    formats: HashMap<u32, &'static str>,
    filled: BTreeMap<&'static str, &'static str>,
    globals: HashMap<String, Vec<(&'static str, &'static str)>>,
}

fn built(text: String) -> &'static str {
    #[cfg(test)]
    FORMATTED.with(|count| count.set(count.get() + 1));
    Box::leak(text.into_boxed_str())
}

/// `kind: reason`, for a record of `kind` that was left out for `skip`.
pub(super) fn skipped(kind: &'static str, skip: Skip) -> &'static str {
    TEXTS.with_borrow_mut(|texts| {
        *texts
            .skipped
            .entry((kind, skip))
            .or_insert_with(|| built(format!("{kind}: {skip:?}")))
    })
}

/// `renderer REASON`, for a renderer a list could not make.
pub(super) fn renderer_left_out(skip: RendererSkip) -> &'static str {
    TEXTS.with_borrow_mut(|texts| {
        *texts
            .renderers
            .entry(skip)
            .or_insert_with(|| built(format!("renderer {skip:?}")))
    })
}

/// The census line of a render texture of graphics format `code` in the frame.
pub(super) fn render_texture_format(code: u32) -> &'static str {
    TEXTS.with_borrow_mut(|texts| {
        *texts
            .formats
            .entry(code)
            .or_insert_with(|| built(format!("frame render texture of format {code}")))
    })
}

/// The census line of the constants the fallback `rule` filled.
pub(super) fn constants_filled(rule: &'static str) -> &'static str {
    TEXTS.with_borrow_mut(|texts| {
        *texts
            .filled
            .entry(rule)
            .or_insert_with(|| built(format!("constants filled by {rule}")))
    })
}

/// `name: kind`, for a texture global of `name` that holds a texture of `kind`.
pub(super) fn global_texture(name: &str, kind: &'static str) -> &'static str {
    TEXTS.with_borrow_mut(|texts| {
        if !texts.globals.contains_key(name) {
            texts.globals.insert(name.to_owned(), Vec::new());
        }
        let held = texts.globals.get_mut(name).expect("inserted above");
        if let Some((_, text)) = held.iter().find(|(held_kind, _)| *held_kind == kind) {
            return *text;
        }
        let text = built(format!("{name}: {kind}"));
        held.push((kind, text));
        text
    })
}

/// Adds `by` to the count under `key`, making the entry only when it is new.
pub(super) fn count(map: &mut BTreeMap<String, usize>, key: &str, by: usize) {
    if let Some(held) = map.get_mut(key) {
        *held += by;
    } else {
        map.insert(key.to_owned(), by);
    }
}

/// Forgets every text built so far, so the next report builds them again.
#[cfg(test)]
pub(super) fn forget() {
    TEXTS.with_borrow_mut(|texts| *texts = Texts::default());
}

/// The census key texts built on this thread so far.
#[cfg(test)]
pub(super) fn formatted() -> usize {
    FORMATTED.with(Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_reads_as_its_line_always_did() {
        forget();
        assert_eq!(
            skipped("DrawMesh", Skip::UnboundTarget),
            "DrawMesh: UnboundTarget"
        );
        assert_eq!(
            renderer_left_out(RendererSkip::MeshUnavailable),
            "renderer MeshUnavailable"
        );
        assert_eq!(render_texture_format(8), "frame render texture of format 8");
        assert_eq!(
            constants_filled("slot scale"),
            "constants filled by slot scale"
        );
        assert_eq!(global_texture("_Sky", "asset"), "_Sky: asset");
        assert_eq!(global_texture("_Sky", "render"), "_Sky: render");
        assert_eq!(formatted(), 6);
    }

    #[test]
    fn counting_under_a_held_key_adds_to_it() {
        let mut map = BTreeMap::new();
        count(&mut map, "a", 1);
        count(&mut map, "a", 2);
        count(&mut map, "b", 1);
        assert_eq!(
            map,
            BTreeMap::from([("a".to_owned(), 3), ("b".to_owned(), 1)])
        );
    }
}
