namespace UnityEngine;

/// <summary>A system's random numbers and the state a particle is born with. The generator is the engine's own and
/// leaves <see cref="Random"/> alone, so simulation does not change the sequence that scripts see.</summary>
public sealed partial class ParticleSystem
{
    // Systems take their first seed in the order they are built, so a run that builds them in the same order repeats.
    private static uint _built;

    private Generator _random = new(++_built);

    /// <summary>Restarts this system's random numbers from <paramref name="seed"/>.</summary>
    internal void SetSeed(uint seed) => _random = new Generator(seed);

    /// <summary>A Weyl sequence passed through the MurmurHash3 finalizer, so neighbouring seeds give unrelated
    /// numbers.</summary>
    private struct Generator(uint seed)
    {
        private uint _state = seed;

        /// <summary>The seed the numbers began from.</summary>
        public uint Seed { get; } = seed;

        public uint Next() => Mix(unchecked(_state += 0x9E3779B9u));

        /// <summary>A number from 0 up to, and not including, 1.</summary>
        public float Value() => Unit(Next());
    }

    /// <summary>The MurmurHash3 finalizer.</summary>
    internal static uint Mix(uint value)
    {
        unchecked
        {
            value = (value ^ (value >> 16)) * 0x85EBCA6Bu;
            value = (value ^ (value >> 13)) * 0xC2B2AE35u;
            return value ^ (value >> 16);
        }
    }

    /// <summary>The top 24 bits of a mixed number as a number from 0 up to, and not including, 1.</summary>
    internal static float Unit(uint mixed) => (mixed >> 8) / 16777216f;

    /// <summary>A new particle placed and aimed by the shape, with the start values the main module has at
    /// <paramref name="cycle"/>, the fraction of the duration passed. The three size axes share one random
    /// factor.</summary>
    private Particle NewParticle(float cycle)
    {
        var settings = main;
        var particle = new Particle { randomSeed = _random.Next() };
        particle.startLifetime = settings.startLifetime.Evaluate(cycle, _random.Value());
        particle.remainingLifetime = particle.startLifetime;
        var speed = settings.startSpeed.Evaluate(cycle, _random.Value());
        particle.startSize3D = StartSize(settings, cycle, _random.Value());
        particle.rotation = settings.startRotation.Evaluate(cycle, _random.Value()) * Mathf.Rad2Deg;
        particle.startColor = settings.startColor.Evaluate(cycle, _random.Value());
        (particle.position, particle.velocity) = InSimulationSpace(FromShape(), speed);
        return particle;
    }

    private static Vector3 StartSize(MainModule settings, float cycle, float factor)
    {
        var x = settings.startSize.Evaluate(cycle, factor);
        return settings.startSize3D
            ? new Vector3(x, settings.startSizeY.Evaluate(cycle, factor), settings.startSizeZ.Evaluate(cycle, factor))
            : new Vector3(x, x, x);
    }
}
