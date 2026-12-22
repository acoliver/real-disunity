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
        let duration = r.f32()?;
        let simulation_speed = r.f32()?;
        let value = Self {
            game_object,
            duration,
            simulation_speed,
            unknown_general_value_a: r.i32()?,
            unknown_general_value_b: r.i32()?,
            unknown_general_value_c: r.i32()?,
            unknown_general_value_d: r.f32()?,
            unknown_field_1: r.f32()?,
            unknown_general_value_e: r.i32()?,
            loop_flag: r.bool()?,
            prewarm: r.bool()?,
            play_on_awake: r.bool()?,
            unknown_general_value_f: r.bool()?,
            unknown_general_value_g: r.i32()?,
            start_delay: MinMaxCurve::read(r)?,
            simulation_space: r.i32()?,
            custom_space_reference: r.pptr()?,
            scaling_mode: r.i32()?,
            unknown_field_2: r.i32()?,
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
            unknown_field_73: MinMaxGradient::read(r)?,
            unknown_field_74: MinMaxCurve::read(r)?,
            unknown_field_75: MinMaxGradient::read(r)?,
            unknown_field_76: i32s(r)?,
            unknown_field_77: r.i32()?,
            unknown_field_78: MinMaxGradient::read(r)?,
            unknown_field_79: MinMaxCurve::read(r)?,
            unknown_field_80: MinMaxCurve::read(r)?,
            unknown_field_81: MinMaxCurve::read(r)?,
            unknown_field_82: MinMaxCurve::read(r)?,
            unknown_field_83: r.i32()?,
            unknown_field_84: r.i32()?,
            unknown_field_85: MinMaxGradient::read(r)?,
            unknown_field_86: MinMaxCurve::read(r)?,
            unknown_field_87: MinMaxCurve::read(r)?,
            unknown_field_88: MinMaxCurve::read(r)?,
            unknown_field_89: MinMaxCurve::read(r)?,
        })
    }
}
