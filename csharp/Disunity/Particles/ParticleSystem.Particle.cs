namespace UnityEngine;

public sealed partial class ParticleSystem
{
    /// <summary>
    /// One particle's state. <see cref="rotation"/> and <see cref="angularVelocity"/> are the z components of
    /// <see cref="rotation3D"/> and <see cref="angularVelocity3D"/>, in degrees. A new particle has a lifetime of
    /// 0, size 1 and a white start color.
    /// </summary>
    public struct Particle
    {
        private Vector3 _startSize;
        private Color32 _startColor;
        private bool _hasStartSize;
        private bool _hasStartColor;

        public Vector3 position { get; set; }

        public Vector3 velocity { get; set; }

        public float startLifetime { get; set; }

        public float remainingLifetime { get; set; }

        public uint randomSeed { get; set; }

        public Vector3 rotation3D { get; set; }

        public Vector3 angularVelocity3D { get; set; }

        public Vector3 axisOfRotation { get; set; }

        public Vector3 startSize3D
        {
            readonly get => _hasStartSize ? _startSize : Vector3.one;
            set => (_startSize, _hasStartSize) = (value, true);
        }

        public float startSize
        {
            readonly get => startSize3D.x;
            set => startSize3D = new Vector3(value, value, value);
        }

        public Color32 startColor
        {
            readonly get => _hasStartColor ? _startColor : new Color32(255, 255, 255, 255);
            set => (_startColor, _hasStartColor) = (value, true);
        }

        public float rotation
        {
            readonly get => rotation3D.z;
            set => rotation3D = new Vector3(rotation3D.x, rotation3D.y, value);
        }

        public float angularVelocity
        {
            readonly get => angularVelocity3D.z;
            set => angularVelocity3D = new Vector3(angularVelocity3D.x, angularVelocity3D.y, value);
        }

        // What velocity over lifetime and noise added in the last step, which is not accumulated into velocity.
        internal Vector3 animatedVelocity { get; set; }

        /// <summary><see cref="velocity"/> plus what velocity over lifetime and noise added in the particle's last
        /// step, before the speed modifier.</summary>
        public readonly Vector3 totalVelocity => velocity + animatedVelocity;

        /// <summary>The x of <see cref="GetCurrentSize3D"/>.</summary>
        public readonly float GetCurrentSize(ParticleSystem system) => GetCurrentSize3D(system).x;

        /// <summary>The start size times the system's size over lifetime at this particle's age, when that module is
        /// enabled. With separate axes, y and z have curves of their own, read with the same random factor as x.</summary>
        public readonly Vector3 GetCurrentSize3D(ParticleSystem system)
        {
            ArgumentNullException.ThrowIfNull(system);
            var module = system.sizeOverLifetime;
            if (!module.enabled) return startSize3D;
            var (age, factor) = (Age, Fixed(randomSeed));
            var x = module.size.Evaluate(age, factor);
            return module.separateAxes
                ? Vector3.Scale(startSize3D, new Vector3(x, module.sizeY.Evaluate(age, factor), module.sizeZ.Evaluate(age, factor)))
                : startSize3D * x;
        }

        /// <summary>The start color times the system's color over lifetime at this particle's age, when that module is enabled.</summary>
        public readonly Color32 GetCurrentColor(ParticleSystem system)
        {
            ArgumentNullException.ThrowIfNull(system);
            var module = system.colorOverLifetime;
            Color start = startColor;
            return module.enabled ? start * module.color.Evaluate(Age, Fixed(randomSeed)) : start;
        }

        /// <summary>The fraction of the lifetime passed, at which the modules read their curves. It is 0 when the
        /// start lifetime is not above 0, and when the start or the remaining lifetime is not finite.</summary>
        internal readonly float Age => startLifetime > 0f && float.IsFinite(startLifetime) && float.IsFinite(remainingLifetime)
            ? 1f - remainingLifetime / startLifetime
            : 0f;

        /// <summary>The random factor of a particle: its seed spread over [0, 1], so the same particle always evaluates the same.</summary>
        internal static float Fixed(uint seed) => (seed % 1000u) / 999f;
    }
}
