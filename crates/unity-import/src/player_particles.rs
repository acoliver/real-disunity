//! Particle system and particle renderer values of a player scene as plan components.

use serde::Serialize;
use worldrunner_unity_serialized::{
    object::PPtr,
    particles::{
        AnimationCurve, MinMaxCurve, MinMaxGradient, ParticleSystem, ParticleSystemRenderer,
    },
};

use crate::plan::PlanComponent;

#[derive(Clone, Debug, Serialize)]
pub struct PlanCurve {
    pub mode: i32,
    pub scalar_max: f32,
    pub scalar_min: f32,
    pub max_curve: PlanAnimationCurve,
    pub min_curve: PlanAnimationCurve,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlanAnimationCurve {
    pub keys: Vec<PlanKeyframe>,
    pub pre_infinity: i32,
    pub post_infinity: i32,
    pub rotation_order: i32,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct PlanKeyframe {
    pub time: f32,
    pub value: f32,
    pub in_slope: f32,
    pub out_slope: f32,
    pub weighted_mode: i32,
    pub in_weight: f32,
    pub out_weight: f32,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct PlanGradientKeys {
    pub colors: [[f32; 4]; 8],
    pub color_times: [u16; 8],
    pub alpha_times: [u16; 8],
    pub mode: u8,
    pub color_space: i8,
    pub color_key_count: u8,
    pub alpha_key_count: u8,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlanGradient {
    pub mode: i32,
    pub max_color: [f32; 4],
    pub min_color: [f32; 4],
    pub max_gradient: PlanGradientKeys,
    pub min_gradient: PlanGradientKeys,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlanBurst {
    pub time: f32,
    pub count: PlanCurve,
    pub cycles: i32,
    pub interval: f32,
    pub probability: f32,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlanParticleSystem {
    pub duration: f32,
    pub simulation_speed: f32,
    pub loop_flag: bool,
    pub prewarm: bool,
    pub play_on_awake: bool,
    pub start_delay: PlanCurve,
    pub simulation_space: i32,
    pub custom_simulation_space: Option<usize>,
    pub scaling_mode: i32,
    pub initial_enabled: bool,
    pub start_lifetime: PlanCurve,
    pub start_speed: PlanCurve,
    pub start_color: PlanGradient,
    pub start_size_x: PlanCurve,
    pub start_size_y: PlanCurve,
    pub start_size_z: PlanCurve,
    pub start_rotation_z: PlanCurve,
    pub max_particles: i32,
    pub size_3d: bool,
    pub gravity_modifier: PlanCurve,
    pub shape_enabled: bool,
    pub shape_type: i32,
    pub shape_angle: f32,
    pub shape_length: f32,
    pub shape_box_thickness: [f32; 3],
    pub shape_radius_thickness: f32,
    pub shape_donut_radius: f32,
    pub shape_position: [f32; 3],
    pub shape_rotation: [f32; 3],
    pub shape_scale: [f32; 3],
    pub shape_radius: f32,
    pub shape_arc: f32,
    pub emission_enabled: bool,
    pub rate_over_time: PlanCurve,
    pub rate_over_distance: PlanCurve,
    pub bursts: Vec<PlanBurst>,
    pub size_over_lifetime_enabled: bool,
    pub size_x: PlanCurve,
    pub size_y: PlanCurve,
    pub size_z: PlanCurve,
    pub size_separate_axes: bool,
    pub rotation_over_lifetime_enabled: bool,
    pub rotation_x: PlanCurve,
    pub rotation_y: PlanCurve,
    pub rotation_z: PlanCurve,
    pub rotation_separate_axes: bool,
    pub color_over_lifetime_enabled: bool,
    pub color_over_lifetime: PlanGradient,
    pub texture_sheet_enabled: bool,
    pub texture_sheet_mode: i32,
    pub texture_sheet_time_mode: i32,
    pub texture_sheet_fps: f32,
    pub frame_over_time: PlanCurve,
    pub start_frame: PlanCurve,
    pub texture_tiles_x: i32,
    pub texture_tiles_y: i32,
    pub texture_animation_type: i32,
    pub texture_row_index: i32,
    pub texture_cycles: f32,
    pub velocity_enabled: bool,
    pub velocity_x: PlanCurve,
    pub velocity_y: PlanCurve,
    pub velocity_z: PlanCurve,
    pub orbital_x: PlanCurve,
    pub orbital_y: PlanCurve,
    pub orbital_z: PlanCurve,
    pub velocity_offset_x: PlanCurve,
    pub velocity_offset_y: PlanCurve,
    pub velocity_offset_z: PlanCurve,
    pub radial_velocity: PlanCurve,
    pub speed_modifier: PlanCurve,
    pub inherit_velocity_enabled: bool,
    pub inherit_velocity_mode: i32,
    pub inherit_velocity_multiplier: PlanCurve,
    pub force_enabled: bool,
    pub force_x: PlanCurve,
    pub force_y: PlanCurve,
    pub force_z: PlanCurve,
    pub external_forces_enabled: bool,
    pub external_forces_multiplier: PlanCurve,
    pub limit_velocity_enabled: bool,
    pub limit_x: PlanCurve,
    pub limit_y: PlanCurve,
    pub limit_z: PlanCurve,
    pub limit_magnitude: PlanCurve,
    pub limit_dampen: f32,
    pub limit_drag: PlanCurve,
    pub noise_enabled: bool,
    pub noise_strength_x: PlanCurve,
    pub noise_strength_y: PlanCurve,
    pub noise_strength_z: PlanCurve,
    pub noise_separate_axes: bool,
    pub noise_frequency: f32,
    pub noise_damping: f32,
    pub noise_octaves: i32,
    pub noise_octave_multiplier: f32,
    pub noise_octave_scale: f32,
    pub noise_quality: i32,
    pub noise_scroll_speed: PlanCurve,
}

fn curve(value: &MinMaxCurve) -> PlanCurve {
    PlanCurve {
        mode: value.mode,
        scalar_max: value.scalar_max,
        scalar_min: value.scalar_min,
        max_curve: animation(&value.max_curve),
        min_curve: animation(&value.min_curve),
    }
}

fn animation(value: &AnimationCurve) -> PlanAnimationCurve {
    PlanAnimationCurve {
        keys: value
            .keys
            .iter()
            .map(|key| PlanKeyframe {
                time: key.time,
                value: key.value,
                in_slope: key.in_slope,
                out_slope: key.out_slope,
                weighted_mode: key.weighted_mode,
                in_weight: key.in_weight,
                out_weight: key.out_weight,
            })
            .collect(),
        pre_infinity: value.pre_infinity,
        post_infinity: value.post_infinity,
        rotation_order: value.rotation_order,
    }
}

fn gradient(value: &MinMaxGradient) -> PlanGradient {
    PlanGradient {
        mode: value.mode,
        max_color: value.max_color,
        min_color: value.min_color,
        max_gradient: gradient_keys(&value.max_gradient),
        min_gradient: gradient_keys(&value.min_gradient),
    }
}

fn gradient_keys(value: &worldrunner_unity_serialized::particles::Gradient) -> PlanGradientKeys {
    PlanGradientKeys {
        colors: value.colors,
        color_times: value.color_times,
        alpha_times: value.alpha_times,
        mode: value.mode,
        color_space: value.color_space,
        color_key_count: value.color_key_count,
        alpha_key_count: value.alpha_key_count,
    }
}

pub(crate) fn plan_particle_system(
    owner: &str,
    system: &ParticleSystem,
    custom_space: Option<usize>,
    differences: &mut Vec<String>,
) -> PlanComponent {
    if system.simulation_space == 2 && custom_space.is_none() {
        differences.push(format!(
            "{owner}: ParticleSystem custom simulation space is outside the planned hierarchy"
        ));
    }
    for (enabled, module) in [
        (system.collision.enabled, "collision"),
        (system.trails.enabled, "trails"),
        (system.rotation_by_speed.enabled, "rotation by speed"),
        (system.color_by_speed.enabled, "color by speed"),
    ] {
        if enabled {
            differences.push(format!(
                "{owner}: ParticleSystem {module} module is not planned"
            ));
        }
    }
    for (enabled, module) in [
        (
            system.velocity_over_lifetime.enabled,
            "velocity over lifetime",
        ),
        (system.force_over_lifetime.enabled, "force over lifetime"),
    ] {
        if enabled {
            differences.push(format!(
                "{owner}: ParticleSystem {module} world space is unknown"
            ));
        }
    }
    if system.unknown_module_block_a.enabled {
        differences.push(format!(
            "{owner}: an unidentified particle module is enabled"
        ));
    }
    if !is_zero_constant(&system.initial.start_rotation_x)
        || !is_zero_constant(&system.initial.start_rotation_y)
    {
        differences.push(format!("{owner}: ParticleSystem start rotation x/y are not planned because their enable flag is unknown"));
    }
    let i = &system.initial;
    let s = &system.shape;
    let e = &system.emission;
    let size = &system.size_over_lifetime;
    let rotation = &system.rotation_over_lifetime;
    let texture = &system.texture_sheet;
    let velocity = &system.velocity_over_lifetime;
    let force = &system.force_over_lifetime;
    let external = &system.external_forces;
    let limit = &system.limit_velocity;
    let noise = &system.noise;
    PlanComponent::ParticleSystem(PlanParticleSystem {
        duration: system.duration,
        simulation_speed: system.simulation_speed,
        loop_flag: system.loop_flag,
        prewarm: system.prewarm,
        play_on_awake: system.play_on_awake,
        start_delay: curve(&system.start_delay),
        simulation_space: system.simulation_space,
        custom_simulation_space: custom_space,
        scaling_mode: system.scaling_mode,
        initial_enabled: i.enabled,
        start_lifetime: curve(&i.start_lifetime),
        start_speed: curve(&i.start_speed),
        start_color: gradient(&i.start_color),
        start_size_x: curve(&i.start_size_x),
        start_size_y: curve(&i.start_size_y),
        start_size_z: curve(&i.start_size_z),
        start_rotation_z: curve(&i.start_rotation_z),
        max_particles: i.max_particles,
        size_3d: i.size_3d,
        gravity_modifier: curve(&i.gravity_modifier),
        shape_enabled: s.enabled,
        shape_type: s.shape_type,
        shape_angle: s.angle,
        shape_length: s.length,
        shape_box_thickness: s.box_thickness,
        shape_radius_thickness: s.radius_thickness,
        shape_donut_radius: s.donut_radius,
        shape_position: s.position,
        shape_rotation: s.rotation,
        shape_scale: s.scale,
        shape_radius: s.radius,
        shape_arc: s.arc,
        emission_enabled: e.enabled,
        rate_over_time: curve(&e.rate_over_time),
        rate_over_distance: curve(&e.rate_over_distance),
        bursts: e
            .bursts
            .iter()
            .map(|burst| PlanBurst {
                time: burst.time,
                count: curve(&burst.count),
                cycles: burst.cycles,
                interval: burst.interval,
                probability: burst.probability,
            })
            .collect(),
        size_over_lifetime_enabled: size.enabled,
        size_x: curve(&size.x),
        size_y: curve(&size.y),
        size_z: curve(&size.z),
        size_separate_axes: size.separate_axes,
        rotation_over_lifetime_enabled: rotation.enabled,
        rotation_x: curve(&rotation.x),
        rotation_y: curve(&rotation.y),
        rotation_z: curve(&rotation.z),
        rotation_separate_axes: rotation.separate_axes,
        color_over_lifetime_enabled: system.color_over_lifetime.enabled,
        color_over_lifetime: gradient(&system.color_over_lifetime.color),
        texture_sheet_enabled: texture.enabled,
        texture_sheet_mode: texture.mode,
        texture_sheet_time_mode: texture.time_mode,
        texture_sheet_fps: texture.fps,
        frame_over_time: curve(&texture.frame_over_time),
        start_frame: curve(&texture.start_frame),
        texture_tiles_x: texture.tiles_x,
        texture_tiles_y: texture.tiles_y,
        texture_animation_type: texture.animation_type,
        texture_row_index: texture.row_index,
        texture_cycles: texture.cycles,
        velocity_enabled: velocity.enabled,
        velocity_x: curve(&velocity.x),
        velocity_y: curve(&velocity.y),
        velocity_z: curve(&velocity.z),
        orbital_x: curve(&velocity.orbital_x),
        orbital_y: curve(&velocity.orbital_y),
        orbital_z: curve(&velocity.orbital_z),
        velocity_offset_x: curve(&velocity.offset_x),
        velocity_offset_y: curve(&velocity.offset_y),
        velocity_offset_z: curve(&velocity.offset_z),
        radial_velocity: curve(&velocity.radial),
        speed_modifier: curve(&velocity.speed_modifier),
        inherit_velocity_enabled: system.inherit_velocity.enabled,
        inherit_velocity_mode: system.inherit_velocity.mode,
        inherit_velocity_multiplier: curve(&system.inherit_velocity.multiplier),
        force_enabled: force.enabled,
        force_x: curve(&force.x),
        force_y: curve(&force.y),
        force_z: curve(&force.z),
        external_forces_enabled: external.enabled,
        external_forces_multiplier: curve(&external.multiplier),
        limit_velocity_enabled: limit.enabled,
        limit_x: curve(&limit.x),
        limit_y: curve(&limit.y),
        limit_z: curve(&limit.z),
        limit_magnitude: curve(&limit.magnitude),
        limit_dampen: limit.dampen,
        limit_drag: curve(&limit.drag),
        noise_enabled: noise.enabled,
        noise_strength_x: curve(&noise.strength_x),
        noise_strength_y: curve(&noise.strength_y),
        noise_strength_z: curve(&noise.strength_z),
        noise_separate_axes: noise.separate_axes,
        noise_frequency: noise.frequency,
        noise_damping: noise.damping,
        noise_octaves: noise.octaves,
        noise_octave_multiplier: noise.octave_multiplier,
        noise_octave_scale: noise.octave_scale,
        noise_quality: noise.quality,
        noise_scroll_speed: curve(&noise.scroll_speed),
    })
}

fn is_zero_constant(value: &MinMaxCurve) -> bool {
    match value.mode {
        0 => value.scalar_max == 0.0,
        3 => value.scalar_max == 0.0 && value.scalar_min == 0.0,
        _ => false,
    }
}

pub(crate) fn plan_particle_renderer(
    owner: &str,
    renderer: &ParticleSystemRenderer,
    materials: Vec<Option<usize>>,
    mut resolve_mesh: impl FnMut(PPtr) -> Result<usize, String>,
    differences: &mut Vec<String>,
) -> PlanComponent {
    let meshes = renderer
        .meshes
        .iter()
        .copied()
        .map(|mesh| {
            if mesh.is_null() {
                None
            } else {
                resolve_mesh(mesh)
                    .map_err(|cause| {
                        differences.push(format!("{owner}: ParticleSystemRenderer mesh {cause}"))
                    })
                    .ok()
            }
        })
        .collect();
    let plan_renderer = crate::renderers::plan_renderer(
        owner,
        "ParticleSystemRenderer",
        &renderer.renderer,
        materials,
        differences,
    );
    PlanComponent::ParticleSystemRenderer {
        renderer: plan_renderer,
        render_mode: renderer.render_mode,
        min_particle_size: renderer.min_particle_size,
        max_particle_size: renderer.max_particle_size,
        camera_velocity_scale: renderer.camera_velocity_scale,
        velocity_scale: renderer.velocity_scale,
        length_scale: renderer.length_scale,
        sorting_fudge: renderer.sorting_fudge,
        alignment: renderer.alignment,
        pivot: renderer.pivot,
        meshes,
    }
}
