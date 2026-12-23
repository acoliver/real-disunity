namespace UnityEngine;

/// <summary>The authored values of a loaded system that no script reaches yet: emission bursts and the modules the
/// public surface lacks. Rotation values are in radians, as authored.</summary>
public sealed partial class ParticleSystem
{
    internal readonly record struct Burst(float time, MinMaxCurve count, int cycleCount, float repeatInterval, float probability);

    internal struct RotationOverLifetimeModule
    {
        private readonly ModuleStore _m;
        internal RotationOverLifetimeModule(ParticleSettings settings) => _m = new(settings, "rotationOverLifetime");

        internal bool enabled { get => _m.Get(false); set => _m.Set(value); }
        internal MinMaxCurve x { get => _m.Get<MinMaxCurve>(0f); set => _m.Set(value); }
        internal MinMaxCurve y { get => _m.Get<MinMaxCurve>(0f); set => _m.Set(value); }
        internal MinMaxCurve z { get => _m.Get<MinMaxCurve>(0f); set => _m.Set(value); }
        internal bool separateAxes { get => _m.Get(false); set => _m.Set(value); }
    }

    internal struct InheritVelocityModule
    {
        private readonly ModuleStore _m;
        internal InheritVelocityModule(ParticleSettings settings) => _m = new(settings, "inheritVelocity");

        internal bool enabled { get => _m.Get(false); set => _m.Set(value); }
        internal int mode { get => _m.Get(0); set => _m.Set(value); }
        internal MinMaxCurve curve { get => _m.Get<MinMaxCurve>(0f); set => _m.Set(value); }
    }

    internal struct ForceOverLifetimeModule
    {
        private readonly ModuleStore _m;
        internal ForceOverLifetimeModule(ParticleSettings settings) => _m = new(settings, "forceOverLifetime");

        internal bool enabled { get => _m.Get(false); set => _m.Set(value); }
        internal MinMaxCurve x { get => _m.Get<MinMaxCurve>(0f); set => _m.Set(value); }
        internal MinMaxCurve y { get => _m.Get<MinMaxCurve>(0f); set => _m.Set(value); }
        internal MinMaxCurve z { get => _m.Get<MinMaxCurve>(0f); set => _m.Set(value); }
    }

    internal struct ExternalForcesModule
    {
        private readonly ModuleStore _m;
        internal ExternalForcesModule(ParticleSettings settings) => _m = new(settings, "externalForces");

        internal bool enabled { get => _m.Get(false); set => _m.Set(value); }
        internal MinMaxCurve multiplier { get => _m.Get<MinMaxCurve>(1f); set => _m.Set(value); }
    }

    internal struct LimitVelocityOverLifetimeModule
    {
        private readonly ModuleStore _m;
        internal LimitVelocityOverLifetimeModule(ParticleSettings settings) => _m = new(settings, "limitVelocityOverLifetime");

        internal bool enabled { get => _m.Get(false); set => _m.Set(value); }
        internal MinMaxCurve limitX { get => _m.Get<MinMaxCurve>(1f); set => _m.Set(value); }
        internal MinMaxCurve limitY { get => _m.Get<MinMaxCurve>(1f); set => _m.Set(value); }
        internal MinMaxCurve limitZ { get => _m.Get<MinMaxCurve>(1f); set => _m.Set(value); }
        internal MinMaxCurve limit { get => _m.Get<MinMaxCurve>(1f); set => _m.Set(value); }
        internal float dampen { get => _m.Get(0f); set => _m.Set(value); }
        internal MinMaxCurve drag { get => _m.Get<MinMaxCurve>(0f); set => _m.Set(value); }
    }

    internal RotationOverLifetimeModule rotationOverLifetime => new(_settings);

    internal InheritVelocityModule inheritVelocity => new(_settings);

    internal ForceOverLifetimeModule forceOverLifetime => new(_settings);

    internal ExternalForcesModule externalForces => new(_settings);

    internal LimitVelocityOverLifetimeModule limitVelocityOverLifetime => new(_settings);
}
