namespace UnityEngine;

/// <summary>
/// The forces and motion that act on a particle during its life. These rules are the engine's choice and have not
/// been checked against the original game. A step reads each curve at the particle's age at its beginning. It first
/// adds gravity and the force over lifetime to <see cref="Particle.velocity"/>, then moves the particle by that
/// velocity plus velocity over lifetime and noise, which are not accumulated, times the speed modifier of velocity over
/// lifetime.
/// <list type="bullet">
/// <item>Gravity is <see cref="Physics.gravity"/> times <c>main.gravityModifier</c>, a world direction.</item>
/// <item>Force over lifetime is an acceleration in units per second squared, local to the object, because the system
/// holds no space for it.</item>
/// <item>Velocity over lifetime is in the module's space, where a custom space counts as world space.</item>
/// <item>A force or velocity that is local to the object is multiplied, for a system in world space, by
/// <see cref="ParticleScale"/> in the object's axes and then turned by its rotation, as the start velocity is at
/// birth. In local space it is stored unscaled, and drawing scales it.</item>
/// <item>Gravity and a world velocity move a particle at the same world speed in both simulation spaces. A system
/// in local space turns them by the inverse of the object's rotation and then stores them divided by
/// <see cref="ParticleScale"/>, which drawing multiplies by. An axis whose scale is 0 stores 0.</item>
/// <item>Rotation over lifetime takes its curves as radians per second, by analogy with the start rotation. That unit
/// is the engine's assumption. Without separate axes only z turns.</item>
/// </list>
/// Each random factor comes from the particle's seed and a constant for its use, so a particle keeps it for life.
/// </summary>
public sealed partial class ParticleSystem
{
    private enum RandomUse : uint
    {
        GravityModifier = 1, VelocityX, VelocityY, VelocityZ, SpeedModifier, ForceX, ForceY, ForceZ,
        RotationX, RotationY, RotationZ, Noise,
    }

    /// <summary>A number from 0 up to, and not including, 1 that a particle's seed gives one use.</summary>
    private static float Factor(uint seed, RandomUse use) => Unit(Mix(unchecked(seed + (uint)use * 0x9E3779B9u)));

    /// <summary>How a vector reaches the simulation space: multiplied by <c>Scale</c> in its own axes, turned, and
    /// then multiplied by <c>After</c> in the axes it has turned into.</summary>
    private readonly record struct Basis(Quaternion Turn, Vector3 Scale, Vector3 After)
    {
        public static Basis Same => new(Quaternion.identity, Vector3.one, Vector3.one);

        public Vector3 Apply(Vector3 vector) => Vector3.Scale(Turn * Vector3.Scale(vector, Scale), After);
    }

    /// <summary>The factors that divide by a scale. An axis whose scale is 0 gets 0, which keeps the stored values
    /// finite.</summary>
    private static Vector3 DividingBy(Vector3 scale) => new(Reciprocal(scale.x), Reciprocal(scale.y), Reciprocal(scale.z));

    private static float Reciprocal(float value) => value == 0f ? 0f : 1f / value;

    /// <summary>A module's three curves. Their random factors are the three uses from <c>First</c> on.</summary>
    private readonly record struct Axes(MinMaxCurve X, MinMaxCurve Y, MinMaxCurve Z, RandomUse First, Basis Into)
    {
        public Vector3 At(float age, uint seed) => Into.Apply(new Vector3(
            X.Evaluate(age, Factor(seed, First)),
            Y.Evaluate(age, Factor(seed, First + 1)),
            Z.Evaluate(age, Factor(seed, First + 2))));
    }

    /// <summary>What a step reads once for all its particles. A module that is off is null.</summary>
    private readonly record struct StepMotion
    {
        public Vector3 Gravity { get; init; }
        public MinMaxCurve GravityModifier { get; init; }
        public Axes? Force { get; init; }
        public Axes? Velocity { get; init; }
        public MinMaxCurve SpeedModifier { get; init; }
        public Axes? Rotation { get; init; }
        public NoiseField? Noise { get; init; }
    }

    private StepMotion ReadMotion()
    {
        var local = main.simulationSpace == ParticleSystemSimulationSpace.Local;
        var (turn, scale) = (transform.rotation, ParticleScale);
        var ofObject = local ? Basis.Same : new Basis(turn, scale, Vector3.one);
        var ofWorld = local ? new Basis(Quaternion.Inverse(turn), Vector3.one, DividingBy(scale)) : Basis.Same;
        var velocity = velocityOverLifetime;
        var moves = velocity.enabled;
        var into = velocity.space == ParticleSystemSimulationSpace.Local ? ofObject : ofWorld;
        var force = forceOverLifetime;
        return new StepMotion
        {
            Gravity = ofWorld.Apply(Physics.gravity),
            GravityModifier = main.gravityModifier,
            Force = force.enabled ? new Axes(force.x, force.y, force.z, RandomUse.ForceX, ofObject) : null,
            Velocity = moves ? new Axes(velocity.x, velocity.y, velocity.z, RandomUse.VelocityX, into) : null,
            SpeedModifier = moves ? velocity.speedModifier : 1f,
            Rotation = ReadRotation(),
            Noise = ReadNoise(),
        };
    }

    private Axes? ReadRotation()
    {
        var module = rotationOverLifetime;
        if (!module.enabled) return null;
        MinMaxCurve none = 0f;
        var (x, y) = module.separateAxes ? (module.x, module.y) : (none, none);
        return new Axes(x, y, module.z, RandomUse.RotationX, Basis.Same);
    }
}
