//! What the adapter hands out for a shader it already registered, without a GPU.

use std::sync::Arc;

use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::runtime::ProgramRuntime;
use worldrunner_render_program::unity::offscreen::OffscreenState;
use worldrunner_render_program::unity::shader::ProgramShader;
use worldrunner_render_program::unity::synthetic::shaders::camera_passes;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork, ShaderSource};

use super::OffscreenAdapter;
use crate::offscreen::defaults::{DefaultTexture, ShaderFill};
use crate::offscreen::frame::{Available, Report, Settings};
use crate::offscreen::shaders::{LoadedShader, ShaderLoadError, ShaderSupply};
use crate::offscreen::tests::support::{IDENTITY, material, shader, snapshot, world};

const EDITED: &str = "edited.assets";

/// A shader that declares `properties` properties, with another queue and other defaults when its
/// source names the file [`EDITED`].
struct Described {
    properties: usize,
}

impl ShaderSupply for Described {
    fn load(&mut self, source: &ShaderSource) -> Result<LoadedShader, ShaderLoadError> {
        let synthetic = camera_passes();
        let program = ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap();
        let (queue, value) = if source.file == EDITED {
            (3000, 2.0)
        } else {
            (2000, 1.0)
        };
        let names: Vec<String> = (0..self.properties)
            .map(|index| format!("_Property{index}"))
            .collect();
        Ok(LoadedShader {
            passes: program.pass_count(),
            program,
            queue,
            texture_defaults: names
                .iter()
                .map(|name| (name.clone(), DefaultTexture::White))
                .collect(),
            declared_defaults: Vec::new(),
            fill: ShaderFill {
                textures: names.clone(),
                declared_textures: names.clone(),
                values: names
                    .into_iter()
                    .map(|name| (name, PropertyValue::Float(value)))
                    .collect(),
                colours: Vec::new(),
            },
        })
    }
}

struct Rig {
    adapter: OffscreenAdapter,
    state: OffscreenState,
}

impl Rig {
    fn new(properties: usize) -> Self {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let runtime = ProgramRuntime::new(
            device,
            SubmissionAuthority::new(queue),
            AllocationBudget(1 << 20),
        );
        Self {
            adapter: OffscreenAdapter::with_supply(Described { properties }, Settings::default()),
            state: OffscreenState::new(&runtime),
        }
    }

    /// Registers the shaders of `snapshot` as the next frame does.
    fn register(&mut self, snapshot: &GraphicsSnapshot) -> Available {
        self.adapter.epoch += 1;
        let mut available = Available::default();
        let mut notes = Report::default();
        self.adapter
            .register_shaders(snapshot, &mut self.state, &mut available, &mut notes);
        assert!(notes.failures.is_empty(), "{:?}", notes.failures);
        assert_eq!(available.shaders.len(), 1);
        available
    }
}

/// A take with one draw, whose material puts its shader in the take.
fn one_shader() -> GraphicsSnapshot {
    let mut world = world();
    let shader = shader(&mut world, "original");
    let material = material(&mut world, shader);
    world
        .record_offscreen(OffscreenWork::DrawMesh {
            mesh: 1,
            matrix: IDENTITY,
            material,
            submesh: 0,
            pass: 0,
            block: None,
            instances: 1,
        })
        .unwrap();
    snapshot(&mut world)
}

#[test]
fn an_unchanged_shader_hands_out_the_same_description_and_revision() {
    let mut rig = Rig::new(1);
    let frame = one_shader();
    let id = *frame.shaders.keys().next().unwrap();

    let first = rig.register(&frame);
    let second = rig.register(&frame);

    assert!(Arc::ptr_eq(&first.shaders[&id], &second.shaders[&id]));
    assert_eq!(first.shader_revisions[&id], second.shader_revisions[&id]);
}

#[test]
fn an_edited_shader_source_replaces_the_description_and_leaves_the_earlier_one_as_it_was() {
    let mut rig = Rig::new(1);
    let original = one_shader();
    let id = *original.shaders.keys().next().unwrap();
    let mut edited = original.clone();
    let shader = edited.shaders.make_mut().get_mut(&id).unwrap();
    shader.source.as_mut().unwrap().file = EDITED.to_owned();

    let first = rig.register(&original);
    let second = rig.register(&edited);

    let (earlier, later) = (&first.shaders[&id], &second.shaders[&id]);
    assert_ne!(first.shader_revisions[&id], second.shader_revisions[&id]);
    assert_eq!((earlier.queue, later.queue), (2000, 3000));
    assert_eq!(earlier.fill.values[0].1, PropertyValue::Float(1.0));
    assert_eq!(later.fill.values[0].1, PropertyValue::Float(2.0));
}

/// The allocations of registering an unchanged shader that declares `properties` properties.
fn repeat_allocations(properties: usize) -> u64 {
    let mut rig = Rig::new(properties);
    let frame = one_shader();
    rig.register(&frame);
    allocation_counter::measure(|| {
        rig.register(&frame);
    })
    .count_total
}

#[test]
fn registering_an_unchanged_shader_allocates_the_same_however_many_properties_it_declares() {
    assert_eq!(repeat_allocations(256), repeat_allocations(1));
}
