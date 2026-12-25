namespace UnityEngine;

/// <summary>The enabled modules that a system holds and does not simulate, each logged once for each system. Texture
/// sheet animation is not among them, because drawing reads it.</summary>
public sealed partial class ParticleSystem
{
    private void LogUnsimulatedModules()
    {
        WarnIf(trails.enabled, Warned.Trails, "trails are not simulated");
        WarnIf(customData.enabled, Warned.CustomData, "custom data is not simulated");
        WarnIf(inheritVelocity.enabled, Warned.InheritVelocity, "inherit velocity is not simulated");
        WarnIf(externalForces.enabled, Warned.ExternalForces, "external forces are not simulated");
        WarnIf(limitVelocityOverLifetime.enabled, Warned.LimitVelocity, "limit velocity over lifetime is not simulated");
        WarnIf(HasUnsimulatedVelocity(), Warned.OrbitalVelocity,
            "orbital, offset and radial velocity over lifetime are not simulated");
    }

    private bool HasUnsimulatedVelocity()
    {
        var module = velocityOverLifetime;
        if (!module.enabled) return false;
        var orbital = IsConstantZero(module.orbitalX) && IsConstantZero(module.orbitalY) && IsConstantZero(module.orbitalZ);
        var offset = IsConstantZero(module.orbitalOffsetX) && IsConstantZero(module.orbitalOffsetY)
            && IsConstantZero(module.orbitalOffsetZ);
        return !(orbital && offset && IsConstantZero(module.radial));
    }

    private static bool IsConstantZero(MinMaxCurve curve) =>
        curve.mode == ParticleSystemCurveMode.Constant && curve.constant == 0f;

    private void WarnIf(bool applies, Warned what, string message)
    {
        if (applies) WarnOnce(what, message);
    }
}
