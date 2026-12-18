use std::sync::Arc;
use worldrunner_render_program::ids::{MaterialId as FrameMaterialId, TextureId};
use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Record};
use worldrunner_world_simulation::World;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialEdit, MaterialId, OffscreenWork, PropertyValue, RenderTextureId,
    ShaderId, TargetRef, TextureRef, WorldShader,
};

use super::adaptation::adapt_retained;
use super::materials::MaterialCache;
use super::{Adapted, Available, Settings, adapt};
use crate::offscreen::tests::support::{
    available, material, render_texture, set, set_global_in_earlier_take, shader, snapshot,
    texture_slot, world,
};

struct Scene {
    world: World,
    shaders: [ShaderId; 2],
    materials: Vec<MaterialId>,
    sampled: RenderTextureId,
    source: RenderTextureId,
    target: RenderTextureId,
    cache: MaterialCache,
}

impl Scene {
    fn new() -> Self {
        let mut world = world();
        let a = shader(&mut world, "First");
        let b = shader(&mut world, "Second");
        let materials = vec![
            material(&mut world, a),
            material(&mut world, a),
            material(&mut world, b),
        ];
        let sampled = render_texture(&mut world, [8, 8]);
        let source = render_texture(&mut world, [8, 8]);
        let target = render_texture(&mut world, [8, 8]);
        let mut scene = Self {
            world,
            shaders: [a, b],
            materials,
            sampled,
            source,
            target,
            cache: MaterialCache::default(),
        };
        scene.bind(0, TextureRef::Render(sampled));
        scene.bind(1, TextureRef::Render(sampled));
        scene.bind(2, TextureRef::Asset(77)); // Missing, so cache hits must replay the diagnostic.
        scene
    }

    fn bind(&mut self, index: usize, texture: TextureRef) {
        set(
            &mut self.world,
            self.materials[index],
            PropertyValue::Texture("_Map".into(), texture_slot(texture)),
        );
    }

    fn write_property(&mut self) {
        set(
            &mut self.world,
            self.materials[0],
            PropertyValue::Float("_Amount".into(), 0.25),
        );
    }

    fn resize(&mut self) {
        let mut texture = *self.world.render_texture(self.sampled).unwrap();
        texture.width *= 2;
        texture.sampler.filter = 0;
        self.world
            .update_render_texture(self.sampled, texture)
            .unwrap();
    }

    fn take(&mut self) -> GraphicsSnapshot {
        for &material in &self.materials {
            self.world
                .record_offscreen(OffscreenWork::Blit {
                    source: TextureRef::Render(self.source),
                    target: TargetRef::Render(self.target),
                    material: Some(material),
                    pass: 0,
                })
                .unwrap();
        }
        snapshot(&mut self.world)
    }

    fn sample(&mut self) -> (Adapted, Adapted) {
        let snapshot = self.take();
        let available = offered(&snapshot);
        let settings = Settings::default();
        let retained = adapt_retained(
            (&snapshot).into(),
            (&available).into(),
            &settings,
            (false, None),
            &mut crate::offscreen::frame::FrameStorage::default(),
            Some(&mut self.cache),
        );
        (retained, adapt(&snapshot, &available, &settings))
    }

    fn rebuilds(&mut self) -> usize {
        self.sample().0.report.material_rebuilds
    }

    fn assert_fresh(&mut self, rebuilds: usize) {
        let (mut retained, mut fresh) = self.sample();
        assert_blit_frame_eq(&retained.frame, &fresh.frame);
        assert_eq!(retained.placements, fresh.placements);
        let actual = std::mem::take(&mut retained.report.material_rebuilds);
        fresh.report.material_rebuilds = 0;
        fresh.report.global_work = retained.report.global_work;
        assert_eq!(retained.report, fresh.report);
        assert_eq!(actual, rebuilds);
    }
}

fn offered(snapshot: &GraphicsSnapshot) -> Available {
    let mut offered = available(snapshot, 1, &[]);
    for (id, info) in &mut offered.shaders {
        let revised = snapshot.shaders[id].name == "Revised";
        let revision = if revised { 2 } else { 1 };
        let value = if revised { 3.0 } else { 1.0 };
        offered.shader_revisions.insert(*id, revision);
        info.fill.values.push((
            "_Default".into(),
            worldrunner_render_program::properties::PropertyValue::Float(value),
        ));
    }
    offered
}

fn blits(frame: &OffscreenFrame) -> Vec<(TextureId, TextureId, Option<FrameMaterialId>, usize)> {
    frame
        .records
        .iter()
        .map(|record| match *record {
            Record::Blit {
                source,
                target,
                material,
                pass,
            } => (source, target, material, pass),
            ref other => panic!("expected a blit, got {other:?}"),
        })
        .collect()
}

fn assert_blit_frame_eq(actual: &OffscreenFrame, fresh: &OffscreenFrame) {
    assert_eq!(actual.main_texture, fresh.main_texture);
    assert_eq!(actual.blit_mesh, fresh.blit_mesh);
    assert_eq!(actual.blit_values, fresh.blit_values);
    assert_eq!(actual.globals, fresh.globals);
    assert_eq!(actual.render_textures, fresh.render_textures);
    assert_eq!(actual.materials.len(), fresh.materials.len());
    for (id, a) in &actual.materials {
        let b = &fresh.materials[id];
        assert_eq!(a.shader, b.shader);
        assert_eq!(a.keywords, b.keywords);
        assert_eq!(a.properties, b.properties);
        assert_eq!(a.fallback, b.fallback);
        assert_eq!(a.below_globals, b.below_globals);
        assert_eq!(a.render_queue, b.render_queue);
    }
    assert_eq!(blits(actual), blits(fresh));
    assert_eq!(actual.undeclared_textures, fresh.undeclared_textures);
    assert_eq!(actual.taps, fresh.taps);
    for frame in [actual, fresh] {
        assert!(
            frame.renderers.is_empty() && frame.cameras.is_empty() && frame.later_reads.is_empty()
        );
        let probe = &frame.probe;
        assert!(
            probe.targets.is_empty() && probe.test_targets.is_empty() && probe.variants.is_empty()
        );
        assert!(probe.object_to_world.is_empty() && probe.view_projection.is_empty());
    }
}

#[test]
fn unchanged_second_adaptation_rebuilds_no_materials() {
    let mut scene = Scene::new();
    assert_eq!(scene.rebuilds(), 3);
    assert_eq!(scene.rebuilds(), 0);
}

#[test]
fn a_property_write_rebuilds_only_its_material() {
    let mut scene = Scene::new();
    assert_eq!(scene.rebuilds(), 3);
    scene.write_property();
    assert_eq!(scene.rebuilds(), 1);
}

#[test]
fn a_render_texture_resize_rebuilds_its_referencing_materials() {
    let mut scene = Scene::new();
    assert_eq!(scene.rebuilds(), 3);
    scene.resize();
    assert_eq!(scene.rebuilds(), 2);
}

#[test]
fn a_shader_revision_rebuilds_its_materials() {
    let mut scene = Scene::new();
    assert_eq!(scene.rebuilds(), 3);
    scene
        .world
        .update_shader(
            scene.shaders[0],
            WorldShader {
                name: "Revised".into(),
                source: None,
            },
        )
        .unwrap();
    scene.assert_fresh(2);
}

#[test]
fn retained_adaptation_matches_fresh_after_each_scripted_change() {
    let mut scene = Scene::new();
    scene.assert_fresh(3);
    scene.assert_fresh(0);
    scene.write_property();
    scene.assert_fresh(1);
    scene
        .world
        .edit_material(
            scene.materials[1],
            MaterialEdit::Keyword {
                name: "DETAIL".into(),
                enabled: true,
            },
        )
        .unwrap();
    scene.assert_fresh(1);
    scene
        .world
        .edit_material(scene.materials[1], MaterialEdit::Shader(scene.shaders[1]))
        .unwrap();
    scene.assert_fresh(1);
    let old_sampled = scene.sampled;
    let new_sampled = render_texture(&mut scene.world, [8, 8]);
    scene.bind(0, TextureRef::Render(new_sampled));
    scene.sampled = new_sampled;
    scene.assert_fresh(1);
    scene.resize();
    scene.assert_fresh(1);
    scene.world.destroy_render_texture(old_sampled).unwrap();
    scene.assert_fresh(1);
    let added = material(&mut scene.world, scene.shaders[0]);
    scene.materials.push(added);
    scene.assert_fresh(1);
    scene.materials.pop();
    scene.assert_fresh(0);
    scene.materials.push(added);
    scene.assert_fresh(1); // An entry absent from the snapshot was dropped.
    scene.materials.pop();
    scene.world.destroy_material(added).unwrap();
    scene.assert_fresh(0);
    set_global_in_earlier_take(&mut scene.world, PropertyValue::Float("_Fog".into(), 0.5));
    scene.assert_fresh(0); // The frame maps world globals independently of material layers.
}
#[test]
fn unchanged_material_cache_reuses_the_mapped_allocation() {
    let mut scene = Scene::new();
    let _ = scene.sample();
    let first = Arc::clone(&scene.cache.entries[&scene.materials[0]].material);
    let _ = scene.sample();
    let second = &scene.cache.entries[&scene.materials[0]].material;
    assert!(Arc::ptr_eq(&first, second));
}
