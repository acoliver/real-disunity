//! The `ParticleSystem` layout, one struct per module. Fields whose meaning the data does
//! not establish keep a neutral name and a comment saying so; the decoder reads every field
//! in order and never seeks.

use super::system::{
    CollisionModule, ColorBySpeedModule, ColorOverLifetimeModule, EmissionModule,
    ExternalForcesModule, ForceOverLifetimeModule, InheritVelocityModule, InitialModule,
    LimitVelocityModule, NoiseModule, ParticleSystem, RotationBySpeedModule,
    RotationOverLifetimeModule, ShapeModule, SizeOverLifetimeModule, TextureSheetModule,
    TrailsModule, UnknownModuleBlockA, VelocityOverLifetimeModule,
};
use crate::{
    ClassId, SerializedError,
    object::{Layout, ObjectReader},
    particles::common::{MinMaxCurve, MinMaxGradient},
};

impl Layout for ParticleSystem {
    const CLASS: ClassId = ClassId::PARTICLE_SYSTEM;

    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let game_object = r.pptr()?;
        let general = GeneralFields::read(r)?;
        let [loop_flag, prewarm, play_on_awake, unknown_general_value_f] =
            [r.bool()?, r.bool()?, r.bool()?, r.bool()?];
        let start = StartFields::read(r)?;
        let modules = Modules::read(r)?;
        r.align()?;
        Ok(Self {
            game_object,
            duration: general.duration,
            simulation_speed: general.simulation_speed,
            unknown_general_value_a: general.unknown_general_value_a,
            unknown_general_value_b: general.unknown_general_value_b,
            unknown_general_value_c: general.unknown_general_value_c,
            unknown_general_value_d: general.unknown_general_value_d,
            unknown_field_1: general.unknown_field_1,
            unknown_general_value_e: general.unknown_general_value_e,
            loop_flag,
            prewarm,
            play_on_awake,
            unknown_general_value_f,
            unknown_general_value_g: start.unknown_general_value_g,
            start_delay: start.start_delay,
            simulation_space: start.simulation_space,
            custom_space_reference: start.custom_space_reference,
            scaling_mode: start.scaling_mode,
            unknown_field_2: start.unknown_field_2,
            initial: modules.initial,
            shape: modules.shape,
            emission: modules.emission,
            size_over_lifetime: modules.size_over_lifetime,
            rotation_over_lifetime: modules.rotation_over_lifetime,
            color_over_lifetime: modules.color_over_lifetime,
            texture_sheet: modules.texture_sheet,
            velocity_over_lifetime: modules.velocity_over_lifetime,
            inherit_velocity: modules.inherit_velocity,
            force_over_lifetime: modules.force_over_lifetime,
            external_forces: modules.external_forces,
            limit_velocity: modules.limit_velocity,
            noise: modules.noise,
            rotation_by_speed: modules.rotation_by_speed,
            color_by_speed: modules.color_by_speed,
            collision: modules.collision,
            unknown_module_block_a: modules.unknown_module_block_a,
            trails: modules.trails,
        })
    }
}

/// The general settings before the flags.
struct GeneralFields {
    duration: f32,
    simulation_speed: f32,
    unknown_general_value_a: i32,
    unknown_general_value_b: i32,
    unknown_general_value_c: i32,
    unknown_general_value_d: f32,
    unknown_field_1: f32,
    unknown_general_value_e: i32,
}

impl GeneralFields {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            duration: r.f32()?,
            simulation_speed: r.f32()?,
            unknown_general_value_a: r.i32()?,
            unknown_general_value_b: r.i32()?,
            unknown_general_value_c: r.i32()?,
            unknown_general_value_d: r.f32()?,
            unknown_field_1: r.f32()?,
            unknown_general_value_e: r.i32()?,
        })
    }
}

/// The general settings between the flags and the modules.
struct StartFields {
    unknown_general_value_g: i32,
    start_delay: MinMaxCurve,
    simulation_space: i32,
    custom_space_reference: crate::object::PPtr,
    scaling_mode: i32,
    unknown_field_2: i32,
}

impl StartFields {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            unknown_general_value_g: r.i32()?,
            start_delay: MinMaxCurve::read(r)?,
            simulation_space: r.i32()?,
            custom_space_reference: r.pptr()?,
            scaling_mode: r.i32()?,
            unknown_field_2: r.i32()?,
        })
    }
}

/// Every module, in stored order.
struct Modules {
    initial: InitialModule,
    shape: ShapeModule,
    emission: EmissionModule,
    size_over_lifetime: SizeOverLifetimeModule,
    rotation_over_lifetime: RotationOverLifetimeModule,
    color_over_lifetime: ColorOverLifetimeModule,
    texture_sheet: TextureSheetModule,
    velocity_over_lifetime: VelocityOverLifetimeModule,
    inherit_velocity: InheritVelocityModule,
    force_over_lifetime: ForceOverLifetimeModule,
    external_forces: ExternalForcesModule,
    limit_velocity: LimitVelocityModule,
    noise: NoiseModule,
    rotation_by_speed: RotationBySpeedModule,
    color_by_speed: ColorBySpeedModule,
    collision: CollisionModule,
    unknown_module_block_a: UnknownModuleBlockA,
    trails: TrailsModule,
}

impl Modules {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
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
            unknown_module_block_a: UnknownModuleBlockA::read(r)?,
            trails: TrailsModule::read(r)?,
        })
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
            unknown_field_3: r.f32()?,
            unknown_field_4: r.i32()?,
            max_particles: r.i32()?,
            unknown_field_5: i32s(r)?,
            size_3d: r.bool()?,
            unknown_initial_value_a: r.bool()?,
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
            unknown_field_6: i32s(r)?,
            unknown_field_7: MinMaxCurve::read(r)?,
            unknown_field_8: i32s(r)?,
            unknown_field_9: r.i32()?,
            unknown_field_10: floats(r)?,
            radius: r.f32()?,
            unknown_field_11: i32s(r)?,
            unknown_field_12: MinMaxCurve::read(r)?,
            arc: r.f32()?,
            unknown_field_13: i32s(r)?,
            unknown_field_14: MinMaxCurve::read(r)?,
        })
    }
}

impl EmissionModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            rate_over_time: MinMaxCurve::read(r)?,
            rate_over_distance: MinMaxCurve::read(r)?,
            unknown_field_15: r.i32()?,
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
            unknown_field_16: r.i32()?,
            unknown_field_17: r.f32()?,
            tiles_x: r.i32()?,
            tiles_y: r.i32()?,
            animation_type: r.i32()?,
            row_index: r.i32()?,
            cycles: r.f32()?,
            unknown_field_18: i32s(r)?,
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
            unknown_module_value_a: one_bool(r)?,
        })
    }
}

impl InheritVelocityModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            mode: r.i32()?,
            multiplier: MinMaxCurve::read(r)?,
            unknown_field_19: r.i32()?,
            unknown_field_20: MinMaxCurve::read(r)?,
            unknown_field_21: floats(r)?,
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
            unknown_module_value_a: one_bool(r)?,
        })
    }
}

impl ExternalForcesModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            multiplier: MinMaxCurve::read(r)?,
            unknown_field_22: i32s(r)?,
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
            unknown_field_23: r.i32()?,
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
            unknown_field_24: MinMaxCurve::read(r)?,
            unknown_field_25: MinMaxCurve::read(r)?,
            unknown_field_26: MinMaxCurve::read(r)?,
            unknown_field_27: r.i32()?,
            unknown_field_28: MinMaxCurve::read(r)?,
            unknown_field_29: MinMaxCurve::read(r)?,
            unknown_field_30: MinMaxCurve::read(r)?,
            unknown_field_31: r.i32()?,
            unknown_field_32: MinMaxCurve::read(r)?,
            unknown_field_33: MinMaxCurve::read(r)?,
            unknown_field_34: MinMaxCurve::read(r)?,
            unknown_field_35: r.i32()?,
            unknown_field_36: r.f32()?,
            unknown_field_37: r.i32()?,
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
            unknown_field_38: i32s(r)?,
            unknown_field_39: r.f32()?,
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
            unknown_field_40: r.f32()?,
            unknown_field_41: i32s(r)?,
            unknown_field_42: r.i32()?,
            unknown_references_4768: r.pptrs("collision reference")?,
            unknown_field_43: MinMaxCurve::read(r)?,
            unknown_field_44: MinMaxCurve::read(r)?,
            unknown_field_45: MinMaxCurve::read(r)?,
            unknown_field_46: floats(r)?,
            unknown_field_47: i32s(r)?,
            unknown_field_48: r.f32()?,
            unknown_field_49: i32s(r)?,
            unknown_field_50: r.f32()?,
            unknown_references_5036: r.pptrs("collision reference")?,
        })
    }
}

impl UnknownModuleBlockA {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            unknown_field_51: i32s(r)?,
            enabled: r.i32()? != 0,
            unknown_field_52: r.i32()?,
            unknown_field_53: r.f32()?,
            unknown_field_54: r.i32()?,
            unknown_field_55: r.f32()?,
            unknown_field_56: r.i32()?,
            unknown_field_57: r.i32()?,
            unknown_field_58: r.i32()?,
            unknown_field_59: r.u32()?,
            unknown_field_60: MinMaxCurve::read(r)?,
            unknown_field_61: MinMaxCurve::read(r)?,
            unknown_field_62: r.i32()?,
        })
    }
}

impl TrailsModule {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let settings = TrailSettings::read(r)?;
        let curves = TrailCurves::read(r)?;
        Ok(Self {
            enabled: settings.enabled,
            unknown_field_63: settings.unknown_field_63,
            unknown_field_64: settings.unknown_field_64,
            unknown_field_65: settings.unknown_field_65,
            unknown_field_66: settings.unknown_field_66,
            unknown_field_67: settings.unknown_field_67,
            unknown_field_68: settings.unknown_field_68,
            unknown_field_69: settings.unknown_field_69,
            unknown_field_70: settings.unknown_field_70,
            unknown_field_71: settings.unknown_field_71,
            unknown_field_72: settings.unknown_field_72,
            unknown_field_73: curves.gradient_73,
            unknown_field_74: curves.curve_74,
            unknown_field_75: curves.gradient_75,
            unknown_field_76: curves.pair_76,
            unknown_field_77: curves.value_77,
            unknown_field_78: curves.gradient_78,
            unknown_field_79: curves.curve_79,
            unknown_field_80: curves.curve_80,
            unknown_field_81: curves.curve_81,
            unknown_field_82: curves.curve_82,
            unknown_field_83: curves.value_83,
            unknown_field_84: curves.value_84,
            unknown_field_85: curves.gradient_85,
            unknown_field_86: curves.curve_86,
            unknown_field_87: curves.curve_87,
            unknown_field_88: curves.curve_88,
            unknown_field_89: curves.curve_89,
        })
    }
}

/// The trail fields before the first gradient.
struct TrailSettings {
    enabled: bool,
    unknown_field_63: i32,
    unknown_field_64: f32,
    unknown_field_65: MinMaxCurve,
    unknown_field_66: f32,
    unknown_field_67: i32,
    unknown_field_68: [f32; 2],
    unknown_field_69: i32,
    unknown_field_70: f32,
    unknown_field_71: i32,
    unknown_field_72: i32,
}

impl TrailSettings {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            enabled: r.i32()? != 0,
            unknown_field_63: r.i32()?,
            unknown_field_64: r.f32()?,
            unknown_field_65: MinMaxCurve::read(r)?,
            unknown_field_66: r.f32()?,
            unknown_field_67: r.i32()?,
            unknown_field_68: floats(r)?,
            unknown_field_69: r.i32()?,
            unknown_field_70: r.f32()?,
            unknown_field_71: r.i32()?,
            unknown_field_72: r.i32()?,
        })
    }
}

/// The trail fields from the first gradient on.
struct TrailCurves {
    gradient_73: MinMaxGradient,
    curve_74: MinMaxCurve,
    gradient_75: MinMaxGradient,
    pair_76: [i32; 2],
    value_77: i32,
    gradient_78: MinMaxGradient,
    curve_79: MinMaxCurve,
    curve_80: MinMaxCurve,
    curve_81: MinMaxCurve,
    curve_82: MinMaxCurve,
    value_83: i32,
    value_84: i32,
    gradient_85: MinMaxGradient,
    curve_86: MinMaxCurve,
    curve_87: MinMaxCurve,
    curve_88: MinMaxCurve,
    curve_89: MinMaxCurve,
}

impl TrailCurves {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            gradient_73: MinMaxGradient::read(r)?,
            curve_74: MinMaxCurve::read(r)?,
            gradient_75: MinMaxGradient::read(r)?,
            pair_76: i32s(r)?,
            value_77: r.i32()?,
            gradient_78: MinMaxGradient::read(r)?,
            curve_79: MinMaxCurve::read(r)?,
            curve_80: MinMaxCurve::read(r)?,
            curve_81: MinMaxCurve::read(r)?,
            curve_82: MinMaxCurve::read(r)?,
            value_83: r.i32()?,
            value_84: r.i32()?,
            gradient_85: MinMaxGradient::read(r)?,
            curve_86: MinMaxCurve::read(r)?,
            curve_87: MinMaxCurve::read(r)?,
            curve_88: MinMaxCurve::read(r)?,
            curve_89: MinMaxCurve::read(r)?,
        })
    }
}
