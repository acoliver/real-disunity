namespace UnityEngine;

internal readonly record struct ParticleSheet(bool Enabled, int TilesX, int TilesY, long FrameCount,
    long FirstFrame, ParticleSystemAnimationTimeMode TimeMode, float Fps, int CycleCount,
    ParticleSystem.MinMaxCurve FrameOverTime, ParticleSystem.MinMaxCurve StartFrame)
{
    private static readonly Vector2[] FullUvs = [new(0, 0), new(0, 1), new(1, 1), new(1, 0)];

    public static ParticleSheet Capture(ParticleSystem system)
    {
        var module = system.textureSheetAnimation;
        var enabled = module.enabled;
        if (!enabled) return new(false, 1, 1, 1, 0, ParticleSystemAnimationTimeMode.Lifetime, 0f, 1, default, default);
        var mode = module.mode;
        var timeMode = module.timeMode;
        var sprites = mode != ParticleSystemAnimationMode.Grid;
        var speed = timeMode == ParticleSystemAnimationTimeMode.Speed;
        if (sprites) system.WarnTextureSheetSprites();
        if (speed) system.WarnTextureSheetSpeed();
        if (sprites || speed) return new(false, 1, 1, 1, 0, timeMode, 0f, 1, default, default);
        var tilesX = Math.Max(1, module.numTilesX);
        var tilesY = Math.Max(1, module.numTilesY);
        var animation = module.animation;
        var row = Math.Clamp(module.rowIndex, 0, tilesY - 1);
        var frameCount = animation == ParticleSystemAnimationType.SingleRow ? tilesX : (long)tilesX * tilesY;
        return new(true, tilesX, tilesY, frameCount, animation == ParticleSystemAnimationType.SingleRow ? (long)row * tilesX : 0,
            timeMode, module.fps, module.cycleCount, module.frameOverTime, module.startFrame);
    }

    /// <summary>Writes the corners of the particle's frame: bottom left, top left, top right, bottom right.</summary>
    public void WriteUvs(in ParticleSystem.Particle particle, Span<Vector2> target)
    {
        if (!Enabled)
        {
            FullUvs.CopyTo(target);
            return;
        }
        var seed = particle.randomSeed;
        var start = StartFrame.Evaluate(0f, ParticleSystem.Unit(ParticleSystem.Mix(seed ^ 0xA511E9B3u)));
        var lifetime = particle.Age * CycleCount;
        var position = TimeMode == ParticleSystemAnimationTimeMode.FPS
            ? (particle.startLifetime - particle.remainingLifetime) * Fps + start * FrameCount
            : float.IsFinite(lifetime)
                ? FrameOverTime.Evaluate(Mathf.Repeat(lifetime, 1f), ParticleSystem.Particle.Fixed(seed)) * FrameCount + start * FrameCount
                : float.NaN;
        var localFrame = WrappedFrame(position, FrameCount);
        var frame = FirstFrame + localFrame;
        var row = frame / TilesX;
        var column = frame % TilesX;
        var left = column / (float)TilesX;
        var right = (column + 1) / (float)TilesX;
        var bottom = 1f - (row + 1) / (float)TilesY;
        var top = 1f - row / (float)TilesY;
        (target[0], target[1], target[2], target[3]) =
            (new(left, bottom), new(left, top), new(right, top), new(right, bottom));
    }

    private static long WrappedFrame(float position, long frameCount)
    {
        if (!float.IsFinite(position)) return 0;
        var frame = Math.Floor((double)position);
        return (long)((frame % frameCount + frameCount) % frameCount);
    }
}
