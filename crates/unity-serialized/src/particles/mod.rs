//! Layouts of `ParticleSystem` and `ParticleSystemRenderer`.
//!
//! The field order follows the serialized data observed in Old World and Stranded. Fields
//! whose meaning the data does not establish keep a neutral name and a comment saying so.

pub mod common;
pub mod renderer;
pub mod system;
mod system_read;

pub use common::{AnimationCurve, Burst, Gradient, Keyframe, MinMaxCurve, MinMaxGradient};
pub use renderer::ParticleSystemRenderer;
pub use system::{
    CollisionModule, ColorBySpeedModule, ColorOverLifetimeModule, EmissionModule,
    ExternalForcesModule, ForceOverLifetimeModule, InheritVelocityModule, InitialModule,
    LimitVelocityModule, NoiseModule, ParticleSystem, RotationBySpeedModule,
    RotationOverLifetimeModule, ShapeModule, SizeOverLifetimeModule, TextureSheetModule,
    TrailsModule, UnknownModuleBlockA, VelocityOverLifetimeModule,
};
