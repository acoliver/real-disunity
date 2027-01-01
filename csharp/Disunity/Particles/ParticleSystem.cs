namespace UnityEngine;

/// <summary>
/// A particle system component. Once a frame, after PreLateUpdate and before the canvases render, every active system
/// that plays or holds particles advances by the frame's delta time times <c>main.simulationSpeed</c>, or by the
/// unscaled delta time when <c>main.useUnscaledTime</c> is set. A playing system emits by its rate over time and its
/// bursts after its start delay. A particle takes its start values at birth and is removed when its lifetime ends. In
/// each step gravity and force over lifetime accelerate it, it moves at its velocity plus velocity over lifetime and
/// noise, times the speed modifier, and rotation over lifetime turns it. A paused system stays as it is and a stopped
/// one only ages its particles. A system that does not loop stops emitting at its duration and becomes stopped when its
/// last particle has died.
/// <see cref="Emit(int)"/> adds particles at once and <see cref="Simulate(float, bool, bool, bool)"/> steps a system
/// whatever its play state.
/// <para>These are the engine's choices and have not been checked against the original game. Each system has its own
/// seeded random numbers and leaves <see cref="Random"/> alone; systems take their first seeds in the order they are
/// built. The shape module places a particle and gives its direction; with the module off it is born at the system's
/// origin and moves along +z, its forward axis. The eleven shapes are box, cone, circle, sphere, rectangle, hemisphere,
/// cone volume, donut, box shell, box edge and single-sided edge. An enabled shape of another type emits at the shape's
/// position along its forward axis and is logged once for each system, and so is a box thickness other than 0 on a box
/// shell or box edge, which is not simulated. A particle is stored in <c>main.simulationSpace</c>, where a custom space
/// is treated as world space and logged once for each system, and <c>main.scalingMode</c> chooses the scale that acts
/// on it. The rate over time is evaluated once for
/// each step and the start delay once for each start. When the particle limit is short, the bursts of a step come before
/// its rate. A burst that repeats without end fires once a cycle when its interval is below 0.001 s. A start, by
/// <see cref="Play()"/> or play on awake, of a looping system with <c>main.prewarm</c> set runs it through one duration
/// in steps of <see cref="Time.fixedDeltaTime"/> without its start delay, leaving particles that were already alive as
/// they are.</para>
/// <para>Not simulated yet: box thickness; mesh and sprite shapes; custom simulation spaces; a particle's angular
/// velocity; orbital, offset and radial velocity over lifetime; noise quality; inherit velocity, external forces and
/// limit velocity over lifetime; trails and custom data; rate over distance; and modules the system does not hold, such
/// as collision and sub emitters. An enabled module or setting of these that the system holds is logged once for each
/// system, except a particle's angular velocity and the noise quality. Size and colour over lifetime are applied when
/// read, by <see cref="Particle.GetCurrentSize3D"/> and <see cref="Particle.GetCurrentColor"/>. Live particles are
/// built as camera-facing billboards, with grid texture-sheet UVs. Sprite sheets and Speed time mode keep full UVs
/// and are logged once. Repeating the lifetime curve for each cycle is the engine's choice.</para>
/// <para>The native component marks the object; settings and particles live on the managed component. A clone copies
/// the settings and none of the runtime state, which is the engine's choice: it has no particles, is stopped at time
/// 0 and has random numbers of its own. A new system is stopped at time 0 too. With <c>main.playOnAwake</c> set, a
/// system starts when its object goes from inactive to active in the hierarchy, which an active clone's object does.
/// Going inactive always stops it and clears its particles, including when a parent goes
/// inactive. Adding it to an active object does not start it. It requires a
/// <see cref="ParticleSystemRenderer"/>, which <see cref="GameObject.AddComponent(Type)"/> adds first.</para>
/// </summary>
[RequireComponent(typeof(ParticleSystemRenderer))]
public sealed partial class ParticleSystem : NativeComponent
{
    private enum PlayState { Stopped, Playing, Paused }

    /// <summary>What a system has already logged as not simulated.</summary>
    [Flags]
    internal enum Warned
    {
        None = 0, RateOverDistance = 1, ShapeType = 2, BoxThickness = 4, SimulationSpace = 8, Trails = 16,
        CustomData = 32, InheritVelocity = 64, ExternalForces = 128, LimitVelocity = 256, OrbitalVelocity = 512,
        DrawSort = 1024, DrawStreams = 4096, DrawSheetSprites = 8192, DrawSheetSpeed = 16384, DrawMode = 32768,
        DrawSecondCamera = 65536, DrawZeroScale = 131072, DrawAlignment = 262144, DrawRotation3D = 524288,
    }

    private Warned _warned;

    private readonly ParticleSettings _settings = new();
    private readonly List<Particle> _particles = [];
    private PlayState _state = PlayState.Stopped;
    private float _time;

    public bool isPlaying => _state == PlayState.Playing;

    public bool isPaused => _state == PlayState.Paused;

    public bool isStopped => _state == PlayState.Stopped;

    /// <summary>True while the system plays and its emission has not ended, which for a system that does not loop is
    /// at its duration. It is also true during the start delay and while the emission module is off.</summary>
    public bool isEmitting => _state == PlayState.Playing && !EmissionEnded;

    public int particleCount => _particles.Count;

    /// <summary>Seconds into the system's cycle. A looping system wraps at <c>main.duration</c> and another stops at it.</summary>
    public float time
    {
        get => _time;
        set => _time = Wrap(Math.Max(0f, value));
    }

    private float Wrap(float seconds)
    {
        var duration = main.duration;
        if (duration <= 0f) return 0f;
        return main.loop ? Mathf.Repeat(seconds, duration) : Math.Min(seconds, duration);
    }

    /// <summary>Starts a stopped system from time 0, prewarmed if it is set to be, and resumes a paused one.</summary>
    public void Play() => Play(true);

    public void Play(bool withChildren) => Each(withChildren, system => system.StartPlaying());

    /// <summary>The one start path, for <see cref="Play()"/> and play on awake.</summary>
    private void StartPlaying()
    {
        var starting = _state == PlayState.Stopped;
        _state = PlayState.Playing;
        if (!starting) return;
        ResetEmission();
        Prewarm();
    }

    /// <summary>Stops emitting and keeps the particles.</summary>
    public void Stop() => Stop(true, ParticleSystemStopBehavior.StopEmitting);

    public void Stop(bool withChildren) => Stop(withChildren, ParticleSystemStopBehavior.StopEmitting);

    public void Stop(bool withChildren, ParticleSystemStopBehavior stopBehavior)
    {
        if (!Enum.IsDefined(stopBehavior)) throw new ArgumentOutOfRangeException(nameof(stopBehavior), stopBehavior, "unknown stop behavior");
        Each(withChildren, system => system.StopPlaying(stopBehavior));
    }

    private void StopPlaying(ParticleSystemStopBehavior behavior)
    {
        _state = PlayState.Stopped;
        if (behavior == ParticleSystemStopBehavior.StopEmittingAndClear) _particles.Clear();
    }

    /// <summary>Pauses a playing system; a stopped or paused one stays as it is.</summary>
    public void Pause() => Pause(true);

    public void Pause(bool withChildren) => Each(withChildren, system =>
    {
        if (system._state == PlayState.Playing) system._state = PlayState.Paused;
    });

    /// <summary>Removes the particles and leaves the play state and time.</summary>
    public void Clear() => Clear(true);

    public void Clear(bool withChildren) => Each(withChildren, system => system._particles.Clear());

    public void Simulate(float t) => Simulate(t, true, true, true);

    public void Simulate(float t, bool withChildren) => Simulate(t, withChildren, true, true);

    public void Simulate(float t, bool withChildren, bool restart) => Simulate(t, withChildren, restart, true);

    /// <summary>
    /// Advances the system by <paramref name="t"/> seconds: its particles age and move, its time advances and it
    /// emits, also when it is stopped or paused. The play state does not change. With <paramref name="restart"/> it
    /// first removes the particles and returns the time, start delay, emission and random numbers to their beginning,
    /// so equal calls give equal particles. It does not prewarm. With <paramref name="fixedTimeStep"/> it steps by
    /// <see cref="Time.fixedDeltaTime"/> with one shorter last step, and otherwise takes one step. A negative or
    /// infinite time throws.
    /// </summary>
    public void Simulate(float t, bool withChildren, bool restart, bool fixedTimeStep)
    {
        if (!(t >= 0f && float.IsFinite(t))) throw new ArgumentOutOfRangeException(nameof(t), t, "the simulated time is finite and not negative");
        Each(withChildren, system =>
        {
            if (restart) system.Restart();
            if (fixedTimeStep) system.StepFixed(t);
            else system.Step(t);
        });
    }

    private void Restart()
    {
        _particles.Clear();
        ResetEmission();
        _random = new Generator(_random.Seed);
    }

    /// <summary>Adds <paramref name="count"/> particles at once, born with the start values of the current time, up to
    /// <c>main.maxParticles</c> in all. It does so in any play state, also while the emission module is off. A
    /// negative count throws.</summary>
    public void Emit(int count)
    {
        if (count < 0) throw new ArgumentOutOfRangeException(nameof(count), count, "the emit count is not negative");
        var duration = main.duration;
        var cycle = duration > 0f ? _time / duration : 0f;
        var added = Math.Min(count, main.maxParticles - _particles.Count);
        for (var i = 0; i < added; i++) _particles.Add(NewParticle(cycle));
    }

    /// <summary>True while the system plays or is paused, or holds particles.</summary>
    public bool IsAlive() => IsAlive(true);

    public bool IsAlive(bool withChildren) => Children(withChildren).Any(system => system._state != PlayState.Stopped || system._particles.Count > 0);

    public int GetParticles(Particle[] particles) => GetParticles(particles, particles?.Length ?? 0, 0);

    public int GetParticles(Particle[] particles, int size) => GetParticles(particles, size, 0);

    /// <summary>Copies up to <paramref name="size"/> of the system's particles, starting at the system's particle
    /// <paramref name="offset"/>, to the start of <paramref name="particles"/>, and returns how many it copied.</summary>
    public int GetParticles(Particle[] particles, int size, int offset)
    {
        ArgumentNullException.ThrowIfNull(particles);
        CheckRange(size, offset);
        var count = Math.Max(0, Math.Min(Math.Min(size, particles.Length), _particles.Count - offset));
        _particles.CopyTo(offset, particles, 0, count);
        return count;
    }

    public void SetParticles(Particle[] particles) => SetParticles(particles, particles?.Length ?? 0, 0);

    public void SetParticles(Particle[] particles, int size) => SetParticles(particles, size, 0);

    /// <summary>Keeps the system's first <paramref name="offset"/> particles and follows them with the first
    /// <paramref name="size"/> of <paramref name="particles"/>, up to <c>main.maxParticles</c> in all. An offset past
    /// the particle count throws.</summary>
    public void SetParticles(Particle[] particles, int size, int offset)
    {
        ArgumentNullException.ThrowIfNull(particles);
        CheckRange(size, offset);
        if (size > particles.Length) throw new ArgumentException("the size is larger than the array", nameof(size));
        if (offset > _particles.Count) throw new ArgumentOutOfRangeException(nameof(offset), offset, "the offset is past the particle count");
        _particles.RemoveRange(offset, _particles.Count - offset);
        _particles.AddRange(particles.Take(size));
        var limit = main.maxParticles;
        if (_particles.Count > limit) _particles.RemoveRange(limit, _particles.Count - limit);
    }

    private static void CheckRange(int size, int offset)
    {
        if (size < 0) throw new ArgumentOutOfRangeException(nameof(size), size, "the size is not negative");
        if (offset < 0) throw new ArgumentOutOfRangeException(nameof(offset), offset, "the offset is not negative");
    }

    private IEnumerable<ParticleSystem> Children(bool withChildren) =>
        withChildren ? GetComponentsInChildren<ParticleSystem>(true) : [this];

    private void WarnOnce(Warned what, string message)
    {
        if ((_warned & what) != 0) return;
        _warned |= what;
        Debug.LogWarning($"ParticleSystem '{name}': {message}", this);
    }

    private void WarnOnce(Warned what, bool applies, string message)
    {
        if (applies) WarnOnce(what, message);
    }

    internal void WarnUnsupportedDrawing(ParticleSystemRenderer renderer)
    {
        WarnOnce(Warned.DrawSort, renderer.sortMode != ParticleSystemSortMode.None, "particle sort mode is not drawn");
        WarnOnce(Warned.DrawStreams, renderer.vertexStreams.Length > 4, "extra particle vertex streams are not drawn");
        WarnOnce(Warned.DrawMode, renderer.renderMode is not (ParticleSystemRenderMode.Billboard or ParticleSystemRenderMode.None),
            "particle render mode is not drawn");
        WarnOnce(Warned.DrawAlignment, renderer.alignment is ParticleSystemRenderSpace.Facing or ParticleSystemRenderSpace.Velocity,
            "particle alignment is not drawn; using view alignment");
    }

    internal void WarnTextureSheetSprites() =>
        WarnOnce(Warned.DrawSheetSprites, "Sprites texture sheet mode is not drawn");

    internal void WarnTextureSheetSpeed() =>
        WarnOnce(Warned.DrawSheetSpeed, "Speed texture sheet time mode is not drawn");

    internal void WarnSecondCamera() => WarnOnce(Warned.DrawSecondCamera, "a second camera with another camera view is not drawn");

    internal void WarnZeroScale() => WarnOnce(Warned.DrawZeroScale, "a scale of 0 prevents particle billboards from being drawn");

    internal void WarnUnsupportedRotation3D(bool applies) =>
        WarnOnce(Warned.DrawRotation3D, applies, "particle rotation on the x or y axis is not drawn");

    private void Each(bool withChildren, Action<ParticleSystem> action)
    {
        foreach (var system in Children(withChildren)) action(system);
    }


    /// <summary>A clone takes the settings and none of the runtime state.</summary>
    internal override void CopyManagedState(NativeComponent source, Func<Object, Object> remap) =>
        _settings.CopyFrom(((ParticleSystem)source)._settings, remap);

    public MainModule main => new(_settings);

    public EmissionModule emission => new(_settings);

    public ShapeModule shape => new(_settings);

    public VelocityOverLifetimeModule velocityOverLifetime => new(_settings);

    public ColorOverLifetimeModule colorOverLifetime => new(_settings);

    public SizeOverLifetimeModule sizeOverLifetime => new(_settings);

    public NoiseModule noise => new(_settings);

    public TrailModule trails => new(_settings);

    public CustomDataModule customData => new(_settings);

    public TextureSheetAnimationModule textureSheetAnimation => new(_settings);
}
