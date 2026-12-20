use worldrunner_render_program::ids::RendererId;
use worldrunner_render_program::unity::offscreen::ListPlanKind;
use worldrunner_render_program::unity::offscreen::frame::DrawList;

use super::ids;

pub(super) fn classify_play_draw_list(list: &DrawList) -> Option<ListPlanKind> {
    classify_play_renderer_ids(
        list.camera_ui.is_some(),
        list.draws.iter().map(|draw| draw.renderer),
    )
}

fn classify_play_renderer_ids(
    camera_ui: bool,
    renderers: impl Iterator<Item = RendererId>,
) -> Option<ListPlanKind> {
    if camera_ui {
        return None;
    }
    let mut renderers = renderers;
    let kind = classify_play_renderer_id(renderers.next()?);
    renderers
        .all(|id| classify_play_renderer_id(id) == kind)
        .then_some(kind)
}

fn classify_play_renderer_id(id: RendererId) -> ListPlanKind {
    if ids::is_mesh_draw_renderer(id) {
        ListPlanKind::Mesh
    } else {
        ListPlanKind::Renderer
    }
}

#[cfg(test)]
mod tests {
    use super::{classify_play_renderer_ids, ids};
    use worldrunner_render_program::ids::RendererId;
    use worldrunner_render_program::unity::offscreen::ListPlanKind;

    #[test]
    fn classifies_only_homogeneous_known_play_namespaces_and_omits_ui_or_unknown_lists() {
        let renderer = [RendererId(0), RendererId(8)];
        let mesh = [ids::mesh_draw_renderer(0), ids::mesh_draw_renderer(3)];
        assert!(!ids::is_mesh_draw_renderer(renderer[0]));
        assert!(ids::is_mesh_draw_renderer(mesh[0]));

        let mixed = [RendererId(0), ids::mesh_draw_renderer(1)];
        let empty: [RendererId; 0] = [];

        assert_eq!(
            classify_play_renderer_ids(false, renderer.into_iter()),
            Some(ListPlanKind::Renderer)
        );
        assert_eq!(
            classify_play_renderer_ids(false, mesh.into_iter()),
            Some(ListPlanKind::Mesh)
        );
        assert_eq!(classify_play_renderer_ids(false, mixed.into_iter()), None);
        assert_eq!(classify_play_renderer_ids(false, empty.into_iter()), None);
        assert_eq!(classify_play_renderer_ids(true, renderer.into_iter()), None);
    }
}
