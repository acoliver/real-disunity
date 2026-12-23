namespace UnityEngine;

/// <summary>
/// Where a birth is stored. <see cref="Particle.position"/> and <see cref="Particle.velocity"/> are in the system's
/// simulation space: relative to the object in local space, so that its particles move with it, and in the world in
/// world space, where live particles stay and new ones are born at the object's place, with its rotation. A custom
/// space is treated as world space and logged once for each system.
/// <para><c>main.scalingMode</c> chooses the scale that acts on particles. This is the engine's choice, taken from the
/// mode names. Hierarchy uses the object's whole scale, parents included, and Local only its own
/// <see cref="Transform.localScale"/>. Shape uses the whole scale for the place of birth alone and scales neither
/// velocity nor size. The whole scale is <see cref="Transform.lossyScale"/>, which holds no mirroring sign. In world
/// space the scale is applied at birth to the offset from the object and to the start velocity. In local space the
/// stored values stay unscaled and drawing applies <see cref="ParticleScale"/>, except for the birth place of the
/// Shape mode. Sizes are stored unscaled in every mode.</para>
/// </summary>
public sealed partial class ParticleSystem
{
    private bool _customSpaceLogged;

    /// <summary>The scale of a particle's movement and size: 1 when the scaling mode is Shape.</summary>
    internal Vector3 ParticleScale => main.scalingMode switch
    {
        ParticleSystemScalingMode.Hierarchy => transform.lossyScale,
        ParticleSystemScalingMode.Local => transform.localScale,
        _ => Vector3.one,
    };

    /// <summary>The stored position and velocity of a particle born at the shape's point with the start speed.</summary>
    private (Vector3 Position, Vector3 Velocity) InSimulationSpace(in ShapePoint birth, float speed)
    {
        var space = main.simulationSpace;
        var shapeOnly = main.scalingMode == ParticleSystemScalingMode.Shape;
        var velocity = birth.Direction * speed;
        if (space == ParticleSystemSimulationSpace.Local)
        {
            return (shapeOnly ? Vector3.Scale(birth.Point, transform.lossyScale) : birth.Point, velocity);
        }
        if (space == ParticleSystemSimulationSpace.Custom) LogCustomSpace();
        var (turn, scale) = (transform.rotation, ParticleScale);
        var offset = Vector3.Scale(birth.Point, shapeOnly ? transform.lossyScale : scale);
        return (transform.position + turn * offset, turn * Vector3.Scale(velocity, scale));
    }

    private void LogCustomSpace()
    {
        if (_customSpaceLogged) return;
        _customSpaceLogged = true;
        Debug.LogWarning($"ParticleSystem '{name}': custom simulation space is not simulated, using world space", this);
    }
}
