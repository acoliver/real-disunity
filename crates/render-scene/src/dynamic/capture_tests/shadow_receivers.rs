//! Shared receiver target sets and pipelines for object and terrain shadow captures.

use wgpu::{BindGroup, TextureFormat};

use crate::device::GpuContext;
use crate::dynamic::capture_tests::{HDR, VELOCITY, ambient_group, reflection_group};
use crate::renderer::ScenePipelines;

#[derive(Clone, Copy)]
pub(crate) enum Screen {
    None,
    Ambient,
    Reflection,
}

pub(crate) struct Set {
    pub(crate) name: &'static str,
    screen: Screen,
    pub(crate) velocity: bool,
    pub(crate) samples: u32,
}

pub(crate) const SETS: [Set; 6] = [
    Set {
        name: "shadowed-hdr-1x",
        screen: Screen::None,
        velocity: false,
        samples: 1,
    },
    Set {
        name: "shadowed-hdr-4x",
        screen: Screen::None,
        velocity: false,
        samples: 4,
    },
    Set {
        name: "shadowed-velocity-4x",
        screen: Screen::None,
        velocity: true,
        samples: 4,
    },
    Set {
        name: "shadowed-ssao-1x",
        screen: Screen::Ambient,
        velocity: false,
        samples: 1,
    },
    Set {
        name: "shadowed-ssao-velocity-4x",
        screen: Screen::Ambient,
        velocity: true,
        samples: 4,
    },
    Set {
        name: "shadowed-reflection-velocity-4x",
        screen: Screen::Reflection,
        velocity: true,
        samples: 4,
    },
];

impl Set {
    pub(crate) fn formats(&self) -> Vec<TextureFormat> {
        let mut formats = vec![
            HDR;
            if matches!(self.screen, Screen::Reflection) {
                3
            } else {
                1
            }
        ];
        if self.velocity {
            formats.push(VELOCITY);
        }
        formats
    }

    pub(crate) fn supported(&self, context: &GpuContext) -> bool {
        self.formats()
            .iter()
            .chain(&[TextureFormat::Depth32Float])
            .all(|&format| {
                context
                    .adapter()
                    .get_texture_format_features(format)
                    .flags
                    .sample_count_supported(self.samples)
            })
    }
}

/// Pipelines for the shadow receiver sources and the screen-space group at set three.
pub(crate) fn pipelines(context: &GpuContext, set: &Set) -> (ScenePipelines, Option<BindGroup>) {
    let device = context.device();
    let layout = crate::shadows::water_layout(device);
    let (ssao, reflection) = (
        matches!(set.screen, Screen::Ambient),
        matches!(set.screen, Screen::Reflection),
    );
    let crate::shader::ForwardSourceSet { object, terrain } =
        crate::shadows::receiver_sources(ssao, reflection, set.velocity);
    let (screen_layout, screen) = match set.screen {
        Screen::None => (None, None),
        Screen::Ambient => (
            Some(crate::ssao::ambient_layout(device)),
            Some(ambient_group(device)),
        ),
        Screen::Reflection => {
            let screen_layout = crate::ssr::forward::layout(device);
            let group = reflection_group(device, &screen_layout);
            (Some(screen_layout), Some(group))
        }
    };
    let mut built = ScenePipelines::with_screen_space(
        device,
        crate::renderer::SceneTarget {
            format: HDR,
            samples: set.samples,
        },
        &object,
        &terrain,
        Some(&layout),
        screen_layout.as_ref(),
    );
    built.ssao = ssao;
    (built, screen)
}
