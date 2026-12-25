use super::*;
use crate::draw::{DrawError, PreparedReplacements};
use std::sync::Arc;
use worldrunner_render_plan::SceneReplacements;

/// The albedo of the decal material, which no object uses.
const PICTURE: TextureHandle = TextureHandle::from_raw(1);

fn new_picture() -> SceneTexture {
    texel([26, 204, 51, 255])
}

fn on_picture(texture: SceneTexture) -> SceneReplacements {
    SceneReplacements {
        textures: vec![(PICTURE, texture)],
        ..SceneReplacements::default()
    }
}

struct Rig {
    context: GpuContext,
    pipelines: ScenePipelines,
    gpu: SceneGpu,
}

impl Rig {
    fn new(scene: &RenderScene) -> Self {
        let context = context();
        let pipelines = ScenePipelines::new(
            context.device(),
            ScenePipelineOptions::new(crate::offscreen::OffscreenTarget::SCENE_FORMAT, 1),
        )
        .unwrap();
        let gpu = upload_scene(context.device(), context.submission(), scene, &pipelines).unwrap();
        Self {
            context,
            pipelines,
            gpu,
        }
    }

    fn replace(&mut self, scene: &RenderScene, replacements: &SceneReplacements) {
        let replacement = PreparedReplacements::new(scene, replacements).unwrap();
        self.gpu
            .replace_resources_prepared(
                self.context.device(),
                self.context.submission(),
                &self.pipelines,
                &replacement,
            )
            .unwrap();
    }

    fn draw(&mut self, slot: usize) -> Vec<u8> {
        let mut renderer = crate::compositor::FrameRenderer::hdr(
            &self.context,
            [TARGET, TARGET],
            COLOR_FORMAT,
            1,
            worldrunner_render_post::ToneMap::Clamp,
            None,
        )
        .unwrap();
        renderer.select_frame_slot(slot);
        self.gpu.select_frame_slot(slot);
        capture_with_renderer(
            &self.context,
            &mut renderer,
            (&mut self.gpu, &self.pipelines),
            true,
        )
    }
}

/// What a decal placed on a scene uploaded with `texture` from the start looks like.
fn placed_from_the_start(texture: SceneTexture) -> Vec<u8> {
    let mut scene = source(false, false);
    scene.replace_texture(PICTURE, texture).unwrap();
    Rig::new(&scene.with_decals(vec![decal()]).unwrap()).draw(0)
}

#[test]
fn a_decal_placed_after_a_replacement_shows_the_new_picture() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let expected = placed_from_the_start(new_picture());
    assert_ne!(expected, placed_from_the_start(texel([204, 51, 26, 128])));
    let scene = source(false, false);
    let mut rig = Rig::new(&scene);
    rig.replace(&scene, &on_picture(new_picture()));
    rig.gpu.set_decal_placements(vec![(0, decal())]).unwrap();
    assert_eq!(rig.draw(0), expected);
}

#[test]
fn a_decal_placed_again_shows_the_new_picture_in_every_slot_that_drew_the_old_one() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let expected = placed_from_the_start(new_picture());
    let scene = source(false, false);
    let mut rig = Rig::new(&scene);
    rig.gpu.set_decal_placements(vec![(0, decal())]).unwrap();
    for slot in [0, 1] {
        assert_ne!(rig.draw(slot), expected, "slot {slot}");
    }
    // No frame is drawn while the decal is gone, so both slots still bind its old palette.
    rig.gpu.set_decal_placements(vec![]).unwrap();
    rig.replace(&scene, &on_picture(new_picture()));
    rig.gpu.set_decal_placements(vec![(0, decal())]).unwrap();
    for slot in [0, 1] {
        assert_eq!(rig.draw(slot), expected, "slot {slot}");
    }
}

#[test]
fn a_batch_that_names_the_picture_last_drops_the_old_palette() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let expected = placed_from_the_start(new_picture());
    let scene = source(false, false);
    let mut rig = Rig::new(&scene);
    rig.gpu.set_decal_placements(vec![(0, decal())]).unwrap();
    assert_ne!(rig.draw(0), expected);
    rig.gpu.set_decal_placements(vec![]).unwrap();
    let ground = scene.resources().textures()[0].clone();
    let mut batch = on_picture(new_picture());
    batch
        .textures
        .insert(0, (TextureHandle::from_raw(0), ground));
    rig.replace(&scene, &batch);
    rig.gpu.set_decal_placements(vec![(0, decal())]).unwrap();
    assert_eq!(rig.draw(0), expected);
}

#[test]
fn a_replaced_texture_frees_its_old_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut scene = source(false, false);
    let SceneTexture::Texels { bytes, .. } = &scene.resources().textures()[PICTURE.raw() as usize]
    else {
        unreachable!()
    };
    let old = Arc::downgrade(bytes);
    let mut rig = Rig::new(&scene);
    rig.replace(&scene, &on_picture(new_picture()));
    scene.replace_texture(PICTURE, new_picture()).unwrap();
    assert!(old.upgrade().is_none());
}

#[test]
fn a_texture_a_placed_decal_shows_still_needs_a_rebuild() {
    let scene = source(false, false).with_decals(vec![decal()]).unwrap();
    assert!(matches!(
        PreparedReplacements::new(&scene, &on_picture(new_picture())),
        Err(DrawError::NeedsRebuild {
            item: "material",
            index: 1,
            ..
        })
    ));
}
