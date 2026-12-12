use std::sync::Arc;

use super::visibility::Selection;

pub(crate) struct SelectionPublication {
    pub(super) destination: Arc<parking_lot::RwLock<Arc<Selection>>>,
    pub(super) selection: Arc<Selection>,
}

/// A camera or shadow view's selection to publish with the object draws its pass recorded.
pub(crate) struct DrawnObjects {
    pub selection: SelectionPublication,
    pub objects: super::ObjectDraws,
}

pub(crate) struct ColorDraw {
    pub drawn: DrawnObjects,
    pub terrain: super::DrawCount,
    pub sky: super::DrawCount,
    pub shadows: super::ReceiverBindings,
    pub ssao: super::ReceiverBindings,
    /// What an open local-light capture takes from a diagnostic forward draw.
    pub light_statistics: Option<super::LocalLightFrameStatistics>,
}

/// What one draw of a scene feature counted, handed back to the feature after recording.
pub(crate) enum SceneDrawn {
    /// The main camera's depth/normal prepass.
    Prepass(DrawnObjects),
    /// One shadow cascade's objects and the terrain it drew.
    Casters {
        index: u32,
        drawn: DrawnObjects,
        terrain: super::DrawCount,
    },
    /// A colour pass of the main camera, with the terrain geometry it drew.
    Colour {
        draw: ColorDraw,
        geometry: Option<super::TerrainGeometryStatistics>,
    },
    /// The transparent alpha pass, with what an open local-light capture takes from it.
    Blends {
        light_statistics: Option<super::LocalLightFrameStatistics>,
    },
}

impl super::SceneGpu {
    /// What a colour pass that drew `draw` hands back, with the terrain geometry it drew.
    pub(crate) fn colour_drawn(&self, draw: ColorDraw) -> SceneDrawn {
        SceneDrawn::Colour {
            geometry: self.drawing_geometry_statistics(draw.terrain),
            draw,
        }
    }
}

/// Draw results remain local until the scheduler checks its encoder after rendering. The
/// feature stages each draw's result here, in plan order, after the frame's passes are recorded.
#[derive(Default)]
pub(crate) struct DrawPublications {
    selections: Vec<SelectionPublication>,
    color_recorded: bool,
    effects: super::EffectStatistics,
    geometry: Option<super::TerrainGeometryStatistics>,
}

impl DrawPublications {
    /// Stages what one draw counted, as the draw itself used to while it recorded.
    pub fn stage(
        &mut self,
        frame: &mut worldrunner_render_gpu::submission::Publications,
        scene: &super::SceneGpu,
        drawn: SceneDrawn,
    ) {
        let counters = &scene.pass_counters;
        match drawn {
            SceneDrawn::Prepass(drawn) => {
                self.effects.ssao.prepass = super::PassExecution::Ran;
                counters.prepass_objects.stage(frame, drawn.objects);
                self.selections.push(drawn.selection);
            }
            SceneDrawn::Casters {
                index,
                drawn,
                terrain,
            } => {
                let counter = &counters.shadows[index as usize];
                counter.stage(frame, drawn.objects.total());
                counter.stage_added(frame, terrain);
                self.selections.push(drawn.selection);
            }
            SceneDrawn::Colour { draw, geometry } => {
                if let Some(stats) = draw.light_statistics {
                    scene.record_drawn_light_statistics(stats);
                }
                counters.opaque_objects.stage(frame, draw.drawn.objects);
                self.color_recorded = true;
                self.geometry = geometry;
                counters.terrain.stage(frame, draw.terrain);
                counters.sky.stage(frame, draw.sky);
                self.effects.shadows.receivers = draw.shadows;
                self.effects.ssao.receivers = draw.ssao;
                self.selections.push(draw.drawn.selection);
            }
            SceneDrawn::Blends { light_statistics } => {
                if let Some(stats) = light_statistics {
                    scene.record_drawn_light_statistics(stats);
                }
            }
        }
    }

    pub fn install(
        &mut self,
        context: &worldrunner_render_post::PrepareContext<'_>,
        shadows: super::PassInstallation,
        screen: bool,
        ao: Option<worldrunner_render_plan::SceneSsao>,
    ) {
        let mut effects = super::EffectStatistics::default();
        effects.shadows.installation = shadows;
        if context.completed_in_prefix(worldrunner_render_post::PassEntry::new(
            worldrunner_render_post::PassSlot::DepthNormalPrepass,
        )) {
            effects.ssao.prepass = super::PassExecution::Ran;
        }
        if screen {
            effects.ssao.installation = super::PassInstallation::Installed;
            effects.ssao.enabled =
                super::EffectEnabled::from_enabled(ao.is_some_and(|ao| ao.intensity_micro != 0));
        }
        self.effects = effects;
    }

    pub fn prepass_ran(&self) -> bool {
        self.effects.ssao.prepass == super::PassExecution::Ran
    }

    pub fn publish(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
        scene: &super::SceneGpu,
    ) {
        if std::mem::take(&mut self.color_recorded) {
            scene.publish_instance_history(context);
        }
        let destination = scene.pass_counters.geometry.clone();
        let geometry = self.geometry.take();
        crate::compositor::publication::stage(context, &destination.clone(), move || {
            destination.store(geometry);
        });
        let destination = scene.effect_statistics.clone();
        let effects = self.effects;
        crate::compositor::publication::stage(context, &destination.clone(), move || {
            destination.store(effects);
        });
        for SelectionPublication {
            destination,
            selection,
        } in self.selections.drain(..)
        {
            crate::compositor::publication::stage(context, &destination.clone(), move || {
                *destination.write() = selection;
            });
        }
    }
}
