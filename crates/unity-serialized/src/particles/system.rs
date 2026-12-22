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
    pub duration: f32,
    pub simulation_speed: f32,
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

    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let game_object = r.pptr()?;
        let duration = r.f32()?;
        let simulation_speed = r.f32()?;
        let value = Self {
            game_object,
            duration,
            simulation_speed,
            stop_action: r.i32()?,
            culling_mode: r.i32()?,
            ring_buffer_mode: r.i32()?,
            ring_buffer_range: r.f32()?,
            unknown_36: r.f32()?,
            emitter_velocity_mode: r.i32()?,
            loop_flag: r.bool()?,
            prewarm: r.bool()?,
            play_on_awake: r.bool()?,
            use_unscaled_time: r.bool()?,
            auto_random_seed: r.i32()?,
            start_delay: MinMaxCurve::read(r)?,
            simulation_space: r.i32()?,
            custom_space_reference: r.pptr()?,
            scaling_mode: r.i32()?,
            unknown_116: r.i32()?,
            initial: InitialModule::read(r)?,
            shape: ShapeModule::read(r)?,
            emission: EmissionModule::read(r)?,
            size_over_lifetime: SizeOverLifetimeModule::read(r)?,
            rotation_over_lifetime: RotationOverLifetimeModule::read(r)?,
            color_over_lifetime: ColorOverLifetimeModule::read(r)?,
            texture_sheet: TextureSheetModule::read(r)?,
            velocity_over_lifetime: VelocityOverLifetimeModule::read(r)?,
            inherit_velocity: InheritVelocityModule::read(r)?,
            force_over_lifetime: ForceOverLifetimeModule::read(r)?,
            external_forces: ExternalForcesModule::read(r)?,
            limit_velocity: LimitVelocityModule::read(r)?,
            noise: NoiseModule::read(r)?,
            rotation_by_speed: RotationBySpeedModule::read(r)?,
            color_by_speed: ColorBySpeedModule::read(r)?,
            collision: CollisionModule::read(r)?,
            sub_emitters: SubEmittersModule::read(r)?,
            trails: TrailsModule::read(r)?,
        };
        r.align()?;
        Ok(value)
    }
}

fn i32s<const N: usize>(r: &mut ObjectReader<'_>) -> Result<[i32; N], SerializedError> {
    let mut out = [0; N];
    for value in &mut out {
        *value = r.i32()?;
    }
    Ok(out)
}

fn floats<const N: usize>(r: &mut ObjectReader<'_>) -> Result<[f32; N], SerializedError> {
    r.floats()
}

fn curve3(r: &mut ObjectReader<'_>) -> Result<[MinMaxCurve; 3], SerializedError> {
    Ok([
        MinMaxCurve::read(r)?,
        MinMaxCurve::read(r)?,
        MinMaxCurve::read(r)?,
    ])
}

fn one_bool(r: &mut ObjectReader<'_>) -> Result<bool, SerializedError> {
    let value = r.bool()?;
    r.align()?;
    Ok(value)
}

impl InitialModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let enabled = one_bool(r)?;
        Ok(Self {
            enabled,
            start_lifetime: MinMaxCurve::read(r)?,
            start_speed: MinMaxCurve::read(r)?,
            start_color: MinMaxGradient::read(r)?,
            start_size_x: MinMaxCurve::read(r)?,
            start_size_y: MinMaxCurve::read(r)?,
            start_size_z: MinMaxCurve::read(r)?,
            start_rotation_x: MinMaxCurve::read(r)?,
            start_rotation_y: MinMaxCurve::read(r)?,
            start_rotation_z: MinMaxCurve::read(r)?,
            unknown_840: r.f32()?,
            unknown_844: r.i32()?,
            max_particles: r.i32()?,
            unknown_852_860: i32s(r)?,
            size_3d: r.bool()?,
            rotation_3d: r.bool()?,
            gravity_modifier: {
                r.align()?;
                MinMaxCurve::read(r)?
            },
        })
    }
}

impl ShapeModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            shape_type: r.i32()?,
            angle: r.f32()?,
            length: r.f32()?,
            box_thickness: floats(r)?,
            radius_thickness: r.f32()?,
            donut_radius: r.f32()?,
            position: floats(r)?,
            rotation: floats(r)?,
            scale: floats(r)?,
            unknown_984_1000: i32s(r)?,
            unknown_1004: MinMaxCurve::read(r)?,
            unknown_1048_1132: i32s(r)?,
            unknown_1136: r.i32()?,
            unknown_1140_1148: floats(r)?,
            radius: r.f32()?,
            unknown_1156_1160: i32s(r)?,
            unknown_1164: MinMaxCurve::read(r)?,
            arc: r.f32()?,
            unknown_1212_1216: i32s(r)?,
            unknown_1220: MinMaxCurve::read(r)?,
        })
    }
}

impl EmissionModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            rate_over_time: MinMaxCurve::read(r)?,
            rate_over_distance: MinMaxCurve::read(r)?,
            unknown_1356: r.i32()?,
            bursts: crate::particles::common::read_bursts(r)?,
        })
    }
}

impl SizeOverLifetimeModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let enabled = r.i32()? != 0;
        let [x, y, z] = curve3(r)?;
        Ok(Self {
            enabled,
            x,
            y,
            z,
            separate_axes: one_bool(r)?,
        })
    }
}

impl RotationOverLifetimeModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let enabled = r.i32()? != 0;
        let [x, y, z] = curve3(r)?;
        Ok(Self {
            enabled,
            x,
            y,
            z,
            separate_axes: one_bool(r)?,
        })
    }
}

impl ColorOverLifetimeModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            color: MinMaxGradient::read(r)?,
        })
    }
}

impl TextureSheetModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            mode: r.i32()?,
            time_mode: r.i32()?,
            fps: r.f32()?,
            frame_over_time: MinMaxCurve::read(r)?,
            start_frame: MinMaxCurve::read(r)?,
            unknown_2340: r.i32()?,
            unknown_2344: r.f32()?,
            tiles_x: r.i32()?,
            tiles_y: r.i32()?,
            animation_type: r.i32()?,
            row_index: r.i32()?,
            cycles: r.f32()?,
            unknown_2368_2396: i32s(r)?,
        })
    }
}

impl VelocityOverLifetimeModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let enabled = r.i32()? != 0;
        let [x, y, z] = curve3(r)?;
        let [orbital_x, orbital_y, orbital_z] = curve3(r)?;
        let [offset_x, offset_y, offset_z] = curve3(r)?;
        Ok(Self {
            enabled,
            x,
            y,
            z,
            orbital_x,
            orbital_y,
            orbital_z,
            offset_x,
            offset_y,
            offset_z,
            radial: MinMaxCurve::read(r)?,
            speed_modifier: MinMaxCurve::read(r)?,
            world_space: one_bool(r)?,
        })
    }
}

impl InheritVelocityModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            mode: r.i32()?,
            multiplier: MinMaxCurve::read(r)?,
            unknown_2944: r.i32()?,
            unknown_2948: MinMaxCurve::read(r)?,
            unknown_2992_2996: floats(r)?,
        })
    }
}

impl ForceOverLifetimeModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let enabled = r.i32()? != 0;
        let [x, y, z] = curve3(r)?;
        Ok(Self {
            enabled,
            x,
            y,
            z,
            world_space: one_bool(r)?,
        })
    }
}

impl ExternalForcesModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            multiplier: MinMaxCurve::read(r)?,
            unknown_3188_3196: i32s(r)?,
        })
    }
}

impl LimitVelocityModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let enabled = r.i32()? != 0;
        let [x, y, z] = curve3(r)?;
        Ok(Self {
            enabled,
            x,
            y,
            z,
            magnitude: MinMaxCurve::read(r)?,
            unknown_3380: r.i32()?,
            dampen: r.f32()?,
            drag: MinMaxCurve::read(r)?,
        })
    }
}

impl NoiseModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let enabled = r.i32()? != 0;
        let [strength_x, strength_y, strength_z] = curve3(r)?;
        Ok(Self {
            enabled,
            strength_x,
            strength_y,
            strength_z,
            separate_axes: one_bool(r)?,
            frequency: r.f32()?,
            damping: r.f32()?,
            octaves: r.i32()?,
            octave_multiplier: r.f32()?,
            octave_scale: r.f32()?,
            quality: r.i32()?,
            scroll_speed: MinMaxCurve::read(r)?,
            unknown_3640: MinMaxCurve::read(r)?,
            unknown_3740: MinMaxCurve::read(r)?,
            unknown_3840: MinMaxCurve::read(r)?,
            unknown_3940: r.i32()?,
            unknown_3944: MinMaxCurve::read(r)?,
            unknown_3988: MinMaxCurve::read(r)?,
            unknown_4032: MinMaxCurve::read(r)?,
            unknown_4076: r.i32()?,
            unknown_4080: MinMaxCurve::read(r)?,
            unknown_4124: MinMaxCurve::read(r)?,
            unknown_4168: MinMaxCurve::read(r)?,
            unknown_4212: r.i32()?,
            unknown_4216: r.f32()?,
            unknown_4220: r.i32()?,
        })
    }
}

impl RotationBySpeedModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let enabled = r.i32()? != 0;
        let [x, y, z] = curve3(r)?;
        Ok(Self {
            enabled,
            x,
            y,
            z,
            unknown_4360_4364: i32s(r)?,
            unknown_4368: r.f32()?,
        })
    }
}

impl ColorBySpeedModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            color: MinMaxGradient::read(r)?,
        })
    }
}

impl CollisionModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            unknown_4744: r.f32()?,
            unknown_4748_4760: i32s(r)?,
            unknown_4764: r.i32()?,
            unknown_references_4768: r.pptrs("collision reference")?,
            unknown_4844: MinMaxCurve::read(r)?,
            unknown_4888: MinMaxCurve::read(r)?,
            unknown_4932: MinMaxCurve::read(r)?,
            unknown_4976_4984: floats(r)?,
            unknown_4988_4996: i32s(r)?,
            unknown_5000: r.f32()?,
            unknown_5004_5028: i32s(r)?,
            unknown_5032: r.f32()?,
            unknown_references_5036: r.pptrs("collision reference")?,
        })
    }
}

impl SubEmittersModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            unknown_5112_5128: i32s(r)?,
            enabled: r.i32()? != 0,
            unknown_5136: r.i32()?,
            unknown_5140: r.f32()?,
            unknown_5144: r.i32()?,
            unknown_5148: r.f32()?,
            unknown_5152: r.i32()?,
            unknown_5156: r.i32()?,
            unknown_5160: r.i32()?,
            unknown_5164: r.u32()?,
            unknown_5168: MinMaxCurve::read(r)?,
            unknown_5212: MinMaxCurve::read(r)?,
            unknown_5256: r.i32()?,
        })
    }
}

impl TrailsModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            unknown_5264: r.i32()?,
            unknown_5268: r.f32()?,
            unknown_5272: MinMaxCurve::read(r)?,
            unknown_5316: r.f32()?,
            unknown_5320: r.i32()?,
            unknown_5324_5328: floats(r)?,
            unknown_5332: r.i32()?,
            unknown_5336: r.f32()?,
            unknown_5340: r.i32()?,
            unknown_5344: r.i32()?,
            unknown_5348: MinMaxGradient::read(r)?,
            unknown_5712: MinMaxCurve::read(r)?,
            unknown_5756: MinMaxGradient::read(r)?,
            unknown_6120_6124: i32s(r)?,
            unknown_6128: r.i32()?,
            unknown_6132: MinMaxGradient::read(r)?,
            unknown_6496: MinMaxCurve::read(r)?,
            unknown_6540: MinMaxCurve::read(r)?,
            unknown_6584: MinMaxCurve::read(r)?,
            unknown_6628: MinMaxCurve::read(r)?,
            unknown_6672: r.i32()?,
            unknown_6676: r.i32()?,
            unknown_6680: MinMaxGradient::read(r)?,
            unknown_7044: MinMaxCurve::read(r)?,
            unknown_7088: MinMaxCurve::read(r)?,
            unknown_7132: MinMaxCurve::read(r)?,
            unknown_7176: MinMaxCurve::read(r)?,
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
    pub unknown_5164: u32,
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
