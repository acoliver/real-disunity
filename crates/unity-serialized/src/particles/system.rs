//! The `ParticleSystem` layout, one struct per module. Fields whose meaning the data does
//! not establish keep a neutral name and a comment saying so; the decoder reads every field
//! in order and never seeks.

use crate::{
    ClassId, SerializedError,
    object::{Layout, ObjectReader, PPtr},
    particles::common::{MinMaxCurve, MinMaxGradient},
};

/// The fields before the modules: the component header and the emitter's general settings.
#[derive(Clone, Debug, PartialEq)]
pub struct ParticleSystem {
    pub game_object: PPtr,
    pub enabled: bool,
    /// Meaning unknown.
    pub stop_action: i32,
    /// Meaning unknown.
    pub culling_mode: i32,
    /// Meaning unknown.
    pub ring_buffer_mode: i32,
    /// Meaning unknown.
    pub ring_buffer_range: f32,
    /// Meaning unknown.
    pub unknown_36: f32,
    /// Meaning unknown.
    pub emitter_velocity_mode: i32,
    pub loop_flag: bool,
    pub prewarm: bool,
    pub play_on_awake: bool,
    /// Meaning unknown.
    pub use_unscaled_time: bool,
    pub auto_random_seed: i32,
    pub start_delay: MinMaxCurve,
    pub simulation_space: i32,
    pub custom_space_reference: PPtr,
    pub scaling_mode: i32,
    /// Meaning unknown.
    pub unknown_116: i32,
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
    pub sub_emitters: SubEmittersModule,
    pub trails: TrailsModule,
}

impl Layout for ParticleSystem {
    const CLASS: ClassId = ClassId::PARTICLE_SYSTEM;

    fn read(_r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Err(SerializedError::InvalidEnum {
            what: "particle layout",
            value: 0,
        })
    }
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
    pub unknown_840: f32,
    /// Meaning unknown.
    pub unknown_844: i32,
    pub max_particles: i32,
    /// Meaning unknown.
    pub unknown_852_860: [i32; 3],
    pub size_3d: bool,
    /// Meaning unknown.
    pub rotation_3d: bool,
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
    pub unknown_984_1000: [i32; 5],
    /// Meaning unknown.
    pub unknown_1004: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_1048_1132: [i32; 22],
    /// Meaning unknown.
    pub unknown_1136: i32,
    /// Meaning unknown.
    pub unknown_1140_1148: [f32; 3],
    pub radius: f32,
    /// Meaning unknown.
    pub unknown_1156_1160: [i32; 2],
    /// Meaning unknown.
    pub unknown_1164: MinMaxCurve,
    pub arc: f32,
    /// Meaning unknown.
    pub unknown_1212_1216: [i32; 2],
    /// Meaning unknown.
    pub unknown_1220: MinMaxCurve,
}

/// How many particles are emitted and when.
#[derive(Clone, Debug, PartialEq)]
pub struct EmissionModule {
    pub enabled: bool,
    pub rate_over_time: MinMaxCurve,
    pub rate_over_distance: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_1356: i32,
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
    pub unknown_2340: i32,
    /// Meaning unknown.
    pub unknown_2344: f32,
    pub tiles_x: i32,
    pub tiles_y: i32,
    pub animation_type: i32,
    pub row_index: i32,
    pub cycles: f32,
    /// Meaning unknown.
    pub unknown_2368_2396: [i32; 8],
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
    pub world_space: bool,
}

/// Velocity inherited from the emitter.
#[derive(Clone, Debug, PartialEq)]
pub struct InheritVelocityModule {
    pub enabled: bool,
    pub mode: i32,
    pub multiplier: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_2944: i32,
    /// Meaning unknown.
    pub unknown_2948: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_2992_2996: [f32; 2],
}

/// Forces applied over a particle's life.
#[derive(Clone, Debug, PartialEq)]
pub struct ForceOverLifetimeModule {
    pub enabled: bool,
    pub x: MinMaxCurve,
    pub y: MinMaxCurve,
    pub z: MinMaxCurve,
    /// Meaning unknown.
    pub world_space: bool,
}

/// Forces from external fields.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalForcesModule {
    pub enabled: bool,
    pub multiplier: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_3188_3196: [i32; 3],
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
    pub unknown_3380: i32,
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
    pub unknown_3640: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_3740: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_3840: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_3940: i32,
    /// Meaning unknown.
    pub unknown_3944: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_3988: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_4032: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_4076: i32,
    /// Meaning unknown.
    pub unknown_4080: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_4124: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_4168: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_4212: i32,
    /// Meaning unknown.
    pub unknown_4216: f32,
    /// Meaning unknown.
    pub unknown_4220: i32,
}

/// Rotation driven by speed.
#[derive(Clone, Debug, PartialEq)]
pub struct RotationBySpeedModule {
    pub enabled: bool,
    pub x: MinMaxCurve,
    pub y: MinMaxCurve,
    pub z: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_4360_4364: [i32; 2],
    /// Meaning unknown.
    pub unknown_4368: f32,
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
    pub unknown_4744: f32,
    /// Meaning unknown.
    pub unknown_4748_4760: [i32; 4],
    /// Meaning unknown.
    pub unknown_4764: i32,
    /// Meaning unknown.
    pub unknown_references_4768: Vec<PPtr>,
    /// Meaning unknown.
    pub unknown_4844: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_4888: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_4932: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_4976_4984: [f32; 3],
    /// Meaning unknown.
    pub unknown_4988_4996: [i32; 3],
    /// Meaning unknown.
    pub unknown_5000: f32,
    /// Meaning unknown.
    pub unknown_5004_5028: [i32; 7],
    /// Meaning unknown.
    pub unknown_5032: f32,
    /// Meaning unknown.
    pub unknown_references_5036: Vec<PPtr>,
}

/// Particle systems emitted by this one.
#[derive(Clone, Debug, PartialEq)]
pub struct SubEmittersModule {
    /// Meaning unknown.
    pub unknown_5112_5128: [i32; 5],
    pub enabled: bool,
    /// Meaning unknown.
    pub unknown_5136: i32,
    /// Meaning unknown.
    pub unknown_5140: f32,
    /// Meaning unknown.
    pub unknown_5144: i32,
    /// Meaning unknown.
    pub unknown_5148: f32,
    /// Meaning unknown.
    pub unknown_5152: i32,
    /// Meaning unknown.
    pub unknown_5156: i32,
    /// Meaning unknown.
    pub unknown_5160: i32,
    /// Meaning unknown.
    pub unknown_5164: i32,
    /// Meaning unknown.
    pub unknown_5168: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_5212: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_5256: i32,
}

/// Trails left behind particles.
#[derive(Clone, Debug, PartialEq)]
pub struct TrailsModule {
    pub enabled: bool,
    /// Meaning unknown.
    pub unknown_5264: i32,
    /// Meaning unknown.
    pub unknown_5268: f32,
    /// Meaning unknown.
    pub unknown_5272: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_5316: f32,
    /// Meaning unknown.
    pub unknown_5320: i32,
    /// Meaning unknown.
    pub unknown_5324_5328: [f32; 2],
    /// Meaning unknown.
    pub unknown_5332: i32,
    /// Meaning unknown.
    pub unknown_5336: f32,
    /// Meaning unknown.
    pub unknown_5340: i32,
    /// Meaning unknown.
    pub unknown_5344: i32,
    /// Meaning unknown.
    pub unknown_5348: MinMaxGradient,
    /// Meaning unknown.
    pub unknown_5712: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_5756: MinMaxGradient,
    /// Meaning unknown.
    pub unknown_6120_6124: [i32; 2],
    /// Meaning unknown.
    pub unknown_6128: i32,
    /// Meaning unknown.
    pub unknown_6132: MinMaxGradient,
    /// Meaning unknown.
    pub unknown_6496: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_6540: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_6584: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_6628: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_6672: i32,
    /// Meaning unknown.
    pub unknown_6676: i32,
    /// Meaning unknown.
    pub unknown_6680: MinMaxGradient,
    /// Meaning unknown.
    pub unknown_7044: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_7088: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_7132: MinMaxCurve,
    /// Meaning unknown.
    pub unknown_7176: MinMaxCurve,
}
