//! The `ParticleSystem` layout, one struct per module. Fields whose meaning the data does
//! not establish keep a neutral name and a comment saying so; the decoder reads every field
//! in order and never seeks.

use crate::{
    object::PPtr,
    particles::common::{MinMaxCurve, MinMaxGradient},
};

/// The fields before the modules: the component header and the emitter's general settings.
#[derive(Clone, Debug, PartialEq)]
pub struct ParticleSystem {
    pub game_object: PPtr,
    pub duration: f32,
    pub simulation_speed: f32,
    /// Meaning unknown.
    pub unknown_general_value_a: i32,
    /// Meaning unknown.
    pub unknown_general_value_b: i32,
    /// Meaning unknown.
    pub unknown_general_value_c: i32,
    /// Meaning unknown.
    pub unknown_general_value_d: f32,
    /// Meaning unknown.
    pub unknown_field_1: f32,
    /// Meaning unknown.
    pub unknown_general_value_e: i32,
    pub loop_flag: bool,
    pub prewarm: bool,
    pub play_on_awake: bool,
    /// Meaning unknown.
    pub unknown_general_value_f: bool,
    pub unknown_general_value_g: i32,
    pub start_delay: MinMaxCurve,
    pub simulation_space: i32,
    pub custom_space_reference: PPtr,
    pub scaling_mode: i32,
    /// Meaning unknown.
    pub unknown_field_2: i32,
    pub initial: InitialModule,
    pub shape: ShapeModule,
    pub emission: EmissionModule,
    pub size_over_lifetime: SizeOverLifetimeModule,
    pub rotation_over_lifetime: RotationOverLifetimeModule,
    pub color_over_lifetime: ColorOverLifetimeModule,
    pub texture_sheet: TextureSheetModule,
    pub velocity_over_lifetime: VelocityOverLifetimeModule,
    pub inherit_velocity: InheritVelocityModule,
    pub force_over_lifetime: ForceOverLifetimeModule,
    pub external_forces: ExternalForcesModule,
    pub limit_velocity: LimitVelocityModule,
    pub noise: NoiseModule,
    pub rotation_by_speed: RotationBySpeedModule,
    pub color_by_speed: ColorBySpeedModule,
    pub collision: CollisionModule,
    pub unknown_module_block_a: SubEmittersModule,
    pub trails: TrailsModule,
}

/// The values each particle starts with.
#[derive(Clone, Debug, PartialEq)]
pub struct InitialModule {
    pub enabled: bool,
    pub start_lifetime: MinMaxCurve,
    pub start_speed: MinMaxCurve,
    pub start_color: MinMaxGradient,
    pub start_size_x: MinMaxCurve,
    pub start_size_y: MinMaxCurve,
    pub start_size_z: MinMaxCurve,
    pub start_rotation_x: MinMaxCurve,
    pub start_rotation_y: MinMaxCurve,
    pub start_rotation_z: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_3: f32,
    /// Meaning unknown.
    pub unknown_field_4: i32,
    pub max_particles: i32,
    /// Meaning unknown.
    pub unknown_field_5: [i32; 3],
    pub size_3d: bool,
    /// Meaning unknown.
    pub unknown_initial_value_a: bool,
    pub gravity_modifier: MinMaxCurve,
}

/// Where particles are emitted from.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeModule {
    pub enabled: bool,
    /// A `ParticleSystemShapeType` value.
    pub shape_type: i32,
    pub angle: f32,
    pub length: f32,
    pub box_thickness: [f32; 3],
    pub radius_thickness: f32,
    pub donut_radius: f32,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
    /// Meaning unknown.
    pub unknown_field_6: [i32; 5],
    /// Meaning unknown.
    pub unknown_field_7: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_8: [i32; 22],
    /// Meaning unknown.
    pub unknown_field_9: i32,
    /// Meaning unknown.
    pub unknown_field_10: [f32; 3],
    pub radius: f32,
    /// Meaning unknown.
    pub unknown_field_11: [i32; 2],
    /// Meaning unknown.
    pub unknown_field_12: MinMaxCurve,
    pub arc: f32,
    /// Meaning unknown.
    pub unknown_field_13: [i32; 2],
    /// Meaning unknown.
    pub unknown_field_14: MinMaxCurve,
}

/// How many particles are emitted and when.
#[derive(Clone, Debug, PartialEq)]
pub struct EmissionModule {
    pub enabled: bool,
    pub rate_over_time: MinMaxCurve,
    pub rate_over_distance: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_15: i32,
    pub bursts: Vec<crate::particles::common::Burst>,
}

/// Size changes over a particle's life.
#[derive(Clone, Debug, PartialEq)]
pub struct SizeOverLifetimeModule {
    pub enabled: bool,
    pub x: MinMaxCurve,
    pub y: MinMaxCurve,
    pub z: MinMaxCurve,
    pub separate_axes: bool,
}

/// Rotation changes over a particle's life.
#[derive(Clone, Debug, PartialEq)]
pub struct RotationOverLifetimeModule {
    pub enabled: bool,
    pub x: MinMaxCurve,
    pub y: MinMaxCurve,
    pub z: MinMaxCurve,
    pub separate_axes: bool,
}

/// Colour changes over a particle's life.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorOverLifetimeModule {
    pub enabled: bool,
    pub color: MinMaxGradient,
}

/// Which frame of a texture sheet each particle shows.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureSheetModule {
    pub enabled: bool,
    pub mode: i32,
    pub time_mode: i32,
    pub fps: f32,
    pub frame_over_time: MinMaxCurve,
    pub start_frame: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_16: i32,
    /// Meaning unknown.
    pub unknown_field_17: f32,
    pub tiles_x: i32,
    pub tiles_y: i32,
    pub animation_type: i32,
    pub row_index: i32,
    pub cycles: f32,
    /// Meaning unknown.
    pub unknown_field_18: [i32; 8],
}

/// Velocity changes over a particle's life.
#[derive(Clone, Debug, PartialEq)]
pub struct VelocityOverLifetimeModule {
    pub enabled: bool,
    pub x: MinMaxCurve,
    pub y: MinMaxCurve,
    pub z: MinMaxCurve,
    pub orbital_x: MinMaxCurve,
    pub orbital_y: MinMaxCurve,
    pub orbital_z: MinMaxCurve,
    pub offset_x: MinMaxCurve,
    pub offset_y: MinMaxCurve,
    pub offset_z: MinMaxCurve,
    pub radial: MinMaxCurve,
    pub speed_modifier: MinMaxCurve,
    pub unknown_module_value_a: bool,
}

/// Velocity inherited from the emitter.
#[derive(Clone, Debug, PartialEq)]
pub struct InheritVelocityModule {
    pub enabled: bool,
    pub mode: i32,
    pub multiplier: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_19: i32,
    /// Meaning unknown.
    pub unknown_field_20: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_21: [f32; 2],
}

/// Forces applied over a particle's life.
#[derive(Clone, Debug, PartialEq)]
pub struct ForceOverLifetimeModule {
    pub enabled: bool,
    pub x: MinMaxCurve,
    pub y: MinMaxCurve,
    pub z: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_module_value_a: bool,
}

/// Forces from external fields.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalForcesModule {
    pub enabled: bool,
    pub multiplier: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_22: [i32; 3],
}

/// Speed limits.
#[derive(Clone, Debug, PartialEq)]
pub struct LimitVelocityModule {
    pub enabled: bool,
    pub x: MinMaxCurve,
    pub y: MinMaxCurve,
    pub z: MinMaxCurve,
    pub magnitude: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_23: i32,
    pub dampen: f32,
    pub drag: MinMaxCurve,
}

/// Noise-driven movement.
#[derive(Clone, Debug, PartialEq)]
pub struct NoiseModule {
    pub enabled: bool,
    pub strength_x: MinMaxCurve,
    pub strength_y: MinMaxCurve,
    pub strength_z: MinMaxCurve,
    pub separate_axes: bool,
    pub frequency: f32,
    pub damping: f32,
    pub octaves: i32,
    pub octave_multiplier: f32,
    pub octave_scale: f32,
    pub quality: i32,
    pub scroll_speed: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_24: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_25: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_26: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_27: i32,
    /// Meaning unknown.
    pub unknown_field_28: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_29: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_30: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_31: i32,
    /// Meaning unknown.
    pub unknown_field_32: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_33: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_34: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_35: i32,
    /// Meaning unknown.
    pub unknown_field_36: f32,
    /// Meaning unknown.
    pub unknown_field_37: i32,
}

/// Rotation driven by speed.
#[derive(Clone, Debug, PartialEq)]
pub struct RotationBySpeedModule {
    pub enabled: bool,
    pub x: MinMaxCurve,
    pub y: MinMaxCurve,
    pub z: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_38: [i32; 2],
    /// Meaning unknown.
    pub unknown_field_39: f32,
}

/// Colour driven by speed.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorBySpeedModule {
    pub enabled: bool,
    pub color: MinMaxGradient,
}

/// Collisions with planes and other surfaces.
#[derive(Clone, Debug, PartialEq)]
pub struct CollisionModule {
    pub enabled: bool,
    /// Meaning unknown.
    pub unknown_field_40: f32,
    /// Meaning unknown.
    pub unknown_field_41: [i32; 4],
    /// Meaning unknown.
    pub unknown_field_42: i32,
    /// Meaning unknown.
    pub unknown_references_4768: Vec<PPtr>,
    /// Meaning unknown.
    pub unknown_field_43: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_44: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_45: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_46: [f32; 3],
    /// Meaning unknown.
    pub unknown_field_47: [i32; 3],
    /// Meaning unknown.
    pub unknown_field_48: f32,
    /// Meaning unknown.
    pub unknown_field_49: [i32; 7],
    /// Meaning unknown.
    pub unknown_field_50: f32,
    /// Meaning unknown.
    pub unknown_references_5036: Vec<PPtr>,
}

/// Particle systems emitted by this one.
#[derive(Clone, Debug, PartialEq)]
pub struct SubEmittersModule {
    /// Meaning unknown.
    pub unknown_field_51: [i32; 5],
    pub enabled: bool,
    /// Meaning unknown.
    pub unknown_field_52: i32,
    /// Meaning unknown.
    pub unknown_field_53: f32,
    /// Meaning unknown.
    pub unknown_field_54: i32,
    /// Meaning unknown.
    pub unknown_field_55: f32,
    /// Meaning unknown.
    pub unknown_field_56: i32,
    /// Meaning unknown.
    pub unknown_field_57: i32,
    /// Meaning unknown.
    pub unknown_field_58: i32,
    /// Meaning unknown.
    pub unknown_field_59: u32,
    /// Meaning unknown.
    pub unknown_field_60: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_61: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_62: i32,
}

/// Trails left behind particles.
#[derive(Clone, Debug, PartialEq)]
pub struct TrailsModule {
    pub enabled: bool,
    /// Meaning unknown.
    pub unknown_field_63: i32,
    /// Meaning unknown.
    pub unknown_field_64: f32,
    /// Meaning unknown.
    pub unknown_field_65: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_66: f32,
    /// Meaning unknown.
    pub unknown_field_67: i32,
    /// Meaning unknown.
    pub unknown_field_68: [f32; 2],
    /// Meaning unknown.
    pub unknown_field_69: i32,
    /// Meaning unknown.
    pub unknown_field_70: f32,
    /// Meaning unknown.
    pub unknown_field_71: i32,
    /// Meaning unknown.
    pub unknown_field_72: i32,
    /// Meaning unknown.
    pub unknown_field_73: MinMaxGradient,
    /// Meaning unknown.
    pub unknown_field_74: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_75: MinMaxGradient,
    /// Meaning unknown.
    pub unknown_field_76: [i32; 2],
    /// Meaning unknown.
    pub unknown_field_77: i32,
    /// Meaning unknown.
    pub unknown_field_78: MinMaxGradient,
    /// Meaning unknown.
    pub unknown_field_79: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_80: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_81: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_82: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_83: i32,
    /// Meaning unknown.
    pub unknown_field_84: i32,
    /// Meaning unknown.
    pub unknown_field_85: MinMaxGradient,
    /// Meaning unknown.
    pub unknown_field_86: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_87: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_88: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_field_89: MinMaxCurve,
}
