using Disunity.Hosting;

namespace UnityEngine;

/// <summary>One step of a system: particles age, move and die, then the system's time advances and it emits.</summary>
public sealed partial class ParticleSystem
{
    // Seconds of start delay still to run; null until the first step after a start, which evaluates it.
    private float? _delay;

    // The fraction of a particle that the rate over time has earned and not yet emitted.
    private float _owed;

    // What moves the particles in the current step, read by AgeParticles, which every step runs before its births.
    private Motion _motion;

    /// <summary>The emitting part of a step. It begins at system time <c>From</c> and lasts <c>Emitting</c> seconds,
    /// and the step ends <c>Left</c> seconds after <c>From</c>, later than the emission when a system that does not
    /// loop reaches its duration inside the step.</summary>
    private readonly record struct Window(float From, float Emitting, float Left, float Duration)
    {
        /// <summary>The fraction of the cycle passed, <paramref name="offset"/> seconds after <c>From</c>.</summary>
        public float Cycle(float offset)
        {
            var at = From + offset;
            return (at > Duration ? Mathf.Repeat(at, Duration) : at) / Duration;
        }
    }

    /// <summary>The frame's step of every live particle system. The list of live components is the only list of
    /// systems, so destroyed systems and unloaded worlds are not in it.</summary>
    internal static void StepFrame()
    {
        var (scaled, unscaled) = (Time.deltaTime, Time.unscaledDeltaTime);
        foreach (var system in DisunityHost.NativeComponentsOf<ParticleSystem>()) system.StepFrame(scaled, unscaled);
    }

    /// <summary>A playing system emits and advances its time, a stopped one only ages the particles it holds, and a
    /// paused one stays as it is.</summary>
    private void StepFrame(float scaled, float unscaled)
    {
        var playing = _state == PlayState.Playing;
        if (_state == PlayState.Paused || (!playing && _particles.Count == 0) || !gameObject.activeInHierarchy) return;
        var settings = main;
        var seconds = (settings.useUnscaledTime ? unscaled : scaled) * settings.simulationSpeed;
        if (!(seconds > 0f && float.IsFinite(seconds))) return;
        if (!playing)
        {
            AgeParticles(seconds, 0);
            return;
        }
        Step(seconds);
        if (EmissionEnded && _particles.Count == 0) _state = PlayState.Stopped;
    }

    private bool EmissionEnded => !main.loop && _time >= main.duration;

    /// <summary>Advances the system by <paramref name="seconds"/>, whatever its play state. The first
    /// <paramref name="held"/> particles neither age nor move.</summary>
    internal void Step(float seconds, int held = 0)
    {
        AgeParticles(seconds, held);
        EmitOver(PastDelay(seconds));
    }

    /// <summary>Advances by <paramref name="seconds"/> in steps of <see cref="Time.fixedDeltaTime"/> with one
    /// shorter last step, or in one step when the fixed step is not above 0. Each step ends on a multiple of the fixed
    /// step, so rounding does not add up and, from time 0, the last one ends exactly at
    /// <paramref name="seconds"/>.</summary>
    private void StepFixed(float seconds, int held = 0)
    {
        var step = Time.fixedDeltaTime;
        var done = 0f;
        for (var i = 1; done < seconds; i++)
        {
            var next = step > 0f ? Math.Min(i * step, seconds) : seconds;
            Step(next - done, held);
            done = next;
        }
    }

    /// <summary>Runs a looping system with prewarm through one duration without its start delay, and leaves its time
    /// at 0. Particles that are already alive are held as they are.</summary>
    private void Prewarm()
    {
        var settings = main;
        var duration = settings.duration;
        if (!settings.loop || !settings.prewarm || !(duration > 0f && float.IsFinite(duration))) return;
        _delay = 0f;
        StepFixed(duration, _particles.Count);
        _time = 0f;
    }

    private void ResetEmission() => (_time, _delay, _owed, _scrolled) = (0f, null, 0f, 0f);

    /// <summary>Ages and moves the live particles after the first <paramref name="held"/> and removes those whose
    /// lifetime has ended.</summary>
    private void AgeParticles(float seconds, int held)
    {
        // A log handler may clear the system during a prewarm, which leaves fewer particles than were held.
        var live = Math.Min(held, _particles.Count);
        _motion = ReadMotion();
        if (_motion.Noise is { } field) _scrolled += field.ScrollSpeed * seconds;
        for (var i = live; i < _particles.Count; i++)
        {
            var particle = _particles[i];
            if (Survives(ref particle, seconds)) _particles[live++] = particle;
        }
        _particles.RemoveRange(live, _particles.Count - live);
    }

    /// <summary>Accelerates, moves, turns and ages a particle by one step, or by the rest of the step it is born
    /// in. False when its lifetime has ended.</summary>
    private bool Survives(ref Particle particle, float seconds)
    {
        var (age, seed) = (particle.Age, particle.randomSeed);
        var gravity = _motion.Gravity * _motion.GravityModifier.Evaluate(age, Factor(seed, RandomUse.GravityModifier));
        var force = _motion.Force?.At(age, seed) ?? Vector3.zero;
        particle.velocity += (gravity + force) * seconds;
        var noisy = _motion.Noise?.At(particle.position, age, seed) ?? Vector3.zero;
        particle.animatedVelocity = (_motion.Velocity?.At(age, seed) ?? Vector3.zero) + noisy;
        var speed = _motion.SpeedModifier.Evaluate(age, Factor(seed, RandomUse.SpeedModifier));
        particle.position += particle.totalVelocity * (speed * seconds);
        if (_motion.Rotation is { } rotation) particle.rotation3D += rotation.At(age, seed) * (Mathf.Rad2Deg * seconds);
        particle.remainingLifetime -= seconds;
        return particle.remainingLifetime > 0f;
    }

    /// <summary>Runs down the start delay and returns what is left of the step after it.</summary>
    private float PastDelay(float seconds)
    {
        var delay = _delay ?? Math.Max(0f, main.startDelay.Evaluate(0f, _random.Value()));
        var waited = Math.Min(delay, seconds);
        _delay = delay - waited;
        return seconds - waited;
    }

    private void EmitOver(float seconds)
    {
        var (loop, duration) = (main.loop, main.duration);
        var emitting = loop ? seconds : Math.Min(seconds, duration - _time);
        if (duration <= 0f || emitting <= 0f) return;
        var window = new Window(_time, emitting, seconds, duration);
        _time = Wrap(_time + seconds);
        if (!emission.enabled) return;
        LogRateOverDistance();
        EmitBursts(window);
        EmitRate(window);
    }

    private void LogRateOverDistance()
    {
        var rate = emission.rateOverDistance;
        if (rate.mode == ParticleSystemCurveMode.Constant && rate.constant == 0f) return;
        WarnOnce(Warned.RateOverDistance, "rate over distance is not simulated");
    }

    private void EmitBursts(in Window window)
    {
        // A system that does not loop has one cycle, even when rounding puts the window's end past the duration.
        var end = main.loop ? window.From + window.Emitting : Math.Min(window.From + window.Emitting, window.Duration);
        foreach (var burst in emission.bursts)
        {
            for (var cycle = 0; cycle * window.Duration < end; cycle++) EmitBurst(burst, cycle * window.Duration, window);
        }
    }

    /// <summary>Fires the repeats of a burst that the window crosses in the cycle starting at <paramref name="start"/>.
    /// Both ends of the window are taken relative to the cycle, as the next step's beginning is after a wrap, so
    /// that a burst on the boundary between two steps fires in exactly one.</summary>
    private void EmitBurst(in Burst burst, float start, in Window window)
    {
        var (from, until) = (window.From - start, window.From + window.Emitting - start);
        var repeats = burst.cycleCount > 0 ? burst.cycleCount : int.MaxValue;
        for (var i = 0; i < repeats; i++)
        {
            var at = burst.time + i * burst.repeatInterval;
            if (at >= window.Duration || at >= until) return;
            if (at >= from && _random.Value() < burst.probability) BirthBurst(burst, at - from, window);
            // Endless repeats need an interval that advances. One below a millisecond counts as none, so the burst
            // fires once a cycle instead of looping almost without end.
            if (burst.cycleCount <= 0 && !(burst.repeatInterval >= 0.001f)) return;
        }
    }

    private void BirthBurst(in Burst burst, float offset, in Window window)
    {
        var count = Mathf.RoundToInt(burst.count.Evaluate(window.Cycle(offset), _random.Value()));
        for (var i = 0; i < count; i++)
        {
            if (!TryBirth(offset, window)) return;
        }
    }

    /// <summary>Emits the whole particles that the rate over time reaches in the window. The rate is read once, at
    /// the window's beginning.</summary>
    private void EmitRate(in Window window)
    {
        var rate = emission.rateOverTime.Evaluate(window.Cycle(0f), _random.Value());
        if (!(rate > 0f && float.IsFinite(rate))) return;
        var owed = _owed;
        var total = owed + rate * window.Emitting;
        var count = MathF.Floor(total);
        _owed = total - count;
        for (var i = 1; i <= count; i++)
        {
            if (!TryBirth((i - owed) / rate, window)) return;
        }
    }

    /// <summary>Adds a particle born <paramref name="offset"/> seconds into the window, aged and moved to the end of
    /// the step, unless it is dead by then. False when the system is full.</summary>
    private bool TryBirth(float offset, in Window window)
    {
        if (_particles.Count >= main.maxParticles) return false;
        var particle = NewParticle(window.Cycle(offset));
        if (Survives(ref particle, Math.Max(0f, window.Left - offset))) _particles.Add(particle);
        return true;
    }
}
