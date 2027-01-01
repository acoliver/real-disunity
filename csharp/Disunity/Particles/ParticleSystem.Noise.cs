namespace UnityEngine;

/// <summary>
/// The noise module: a velocity read from a smooth field of position and time, in units per second in the simulation
/// space, which the step neither scales nor turns and does not accumulate into <see cref="Particle.velocity"/>. In
/// local space drawing therefore scales it by <see cref="ParticleScale"/>. These meanings are the engine's choice and
/// have not been checked against the original game. Each axis is a value from -1 to 1
/// times that axis's strength at the particle's age. The field is read at the particle's position times the frequency,
/// moved along each axis by the scroll speed times the time the system has run since its last start, which does not
/// wrap with the loop. Each further octave multiplies the amplitude by the octave multiplier, taken as 0 when it is
/// negative, and the frequency by the octave scale, and the sum is divided by the total amplitude. From 1 to 8 octaves
/// are read. With damping other than 0 and a frequency above 0, the strength is divided by the frequency. The quality
/// setting is not read.
/// </summary>
public sealed partial class ParticleSystem
{
    private const int MaxNoiseOctaves = 8;

    // How far the noise field has scrolled since the last start: the sum of scroll speed times step.
    private float _scrolled;

    /// <summary>What a step reads from the noise module for all its particles.</summary>
    private readonly record struct NoiseField
    {
        public MinMaxCurve X { get; init; }
        public MinMaxCurve Y { get; init; }
        public MinMaxCurve Z { get; init; }
        public float Frequency { get; init; }
        public float Damping { get; init; }
        public int Octaves { get; init; }
        public float OctaveMultiplier { get; init; }
        public float OctaveScale { get; init; }
        public float Offset { get; init; }
        public float ScrollSpeed { get; init; }

        public Vector3 At(Vector3 position, float age, uint seed)
        {
            var factor = Factor(seed, RandomUse.Noise);
            var strength = new Vector3(X.Evaluate(age, factor), Y.Evaluate(age, factor), Z.Evaluate(age, factor));
            return Vector3.Scale(Octave(position * Frequency + Vector3.one * Offset), strength) * Damping;
        }

        private Vector3 Octave(Vector3 point)
        {
            var (sum, total, amplitude) = (Vector3.zero, 0f, 1f);
            for (var i = 0; i < Octaves; i++)
            {
                sum += new Vector3(ValueNoise(point, 0), ValueNoise(point, 1), ValueNoise(point, 2)) * amplitude;
                total += amplitude;
                amplitude *= OctaveMultiplier;
                point *= OctaveScale;
            }
            return sum / total;
        }
    }

    private NoiseField? ReadNoise()
    {
        var module = noise;
        if (!module.enabled) return null;
        var (frequency, separate, duration) = (module.frequency, module.separateAxes, main.duration);
        var x = module.strength;
        var cycle = duration > 0f ? _time / duration : 0f;
        return new NoiseField
        {
            X = x,
            Y = separate ? module.strengthY : x,
            Z = separate ? module.strengthZ : x,
            Frequency = frequency,
            Damping = module.damping != 0f && frequency > 0f ? 1f / frequency : 1f,
            Octaves = Math.Clamp(module.octaveCount, 1, MaxNoiseOctaves),
            OctaveMultiplier = Math.Max(0f, module.octaveMultiplier),
            OctaveScale = module.octaveScale,
            Offset = _scrolled,
            ScrollSpeed = module.scrollSpeed.Evaluate(cycle, Factor(_random.Seed, RandomUse.Noise)),
        };
    }

    /// <summary>A number from -1 to 1: random values at the points of the integer lattice, blended smoothly between
    /// them. Each axis has values of its own.</summary>
    private static float ValueNoise(Vector3 point, int axis)
    {
        var (x, y, z) = (MathF.Floor(point.x), MathF.Floor(point.y), MathF.Floor(point.z));
        var (u, v, w) = (Smooth(point.x - x), Smooth(point.y - y), Smooth(point.z - z));
        var (i, j, k) = ((int)x, (int)y, (int)z);
        var near = Mathf.Lerp(Edge(i, j, k, axis, u), Edge(i, j + 1, k, axis, u), v);
        var far = Mathf.Lerp(Edge(i, j, k + 1, axis, u), Edge(i, j + 1, k + 1, axis, u), v);
        return Mathf.Lerp(near, far, w);
    }

    /// <summary>The blend of the lattice values at (i, j, k) and the next point along x.</summary>
    private static float Edge(int i, int j, int k, int axis, float u) =>
        Mathf.Lerp(Lattice(i, j, k, axis), Lattice(i + 1, j, k, axis), u);

    private static float Lattice(int i, int j, int k, int axis)
    {
        var mixed = Mix(unchecked((uint)i ^ Mix(unchecked((uint)j ^ Mix(unchecked((uint)k ^ Mix((uint)axis + 1u)))))));
        return Unit(mixed) * 2f - 1f;
    }

    private static float Smooth(float t) => t * t * (3f - 2f * t);
}
