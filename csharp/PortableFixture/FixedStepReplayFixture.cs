using Disunity.Hosting;
using UnityEngine;

namespace PortableFixture;

public sealed class FixedStepReplayFixture : MonoBehaviour
{
    private const double RealtimeThreshold = 3.0;
    private const int DelayedFrame = 2;
    private const int FrameCount = 24;
    private static readonly Color Before = new(1f, 0f, 0f, 1f);
    private static readonly Color After = new(0f, 1f, 1f, 1f);
    private static readonly Color[] Pixels = new Color[1];

    private Texture2D _source = null!;
    private RenderTexture _target = null!;
    private Texture2D _readback = null!;
    private int _updates;
    private int _kept;
    private bool _expectFixed;
    private bool _delayed;

    [RuntimeInitializeOnLoadMethod]
    private static void Install()
    {
        var realtime = Time.realtimeSinceStartupAsDouble;
        Console.WriteLine(FormattableString.Invariant($"[fixed-replay] startup realtime={realtime:R}"));
        var fixture = DisunityHost.CreateGameObject().AddComponent<FixedStepReplayFixture>();
        fixture._expectFixed = Environment.GetEnvironmentVariable("FIXED_REPLAY_EXPECT_FIXED") == "1";
        fixture._delayed = int.TryParse(Environment.GetEnvironmentVariable("FIXED_REPLAY_DELAY_MS"), out var delay) && delay > 0;
        if (fixture._expectFixed && realtime != 0d)
            throw new InvalidOperationException($"Fixed replay startup realtime was {realtime:R}, expected 0");
        if (!fixture._expectFixed && realtime <= 0d)
            throw new InvalidOperationException($"Baseline startup realtime was {realtime:R}, expected wall time");
        fixture._source = new Texture2D(1, 1, TextureFormat.RGBA32, false, true);
        fixture._target = new RenderTexture(1, 1, 0);
        fixture._readback = new Texture2D(1, 1, TextureFormat.RGBA32, false, true);
        Time.maximumDeltaTime = 0.125f;
        Time.timeScale = 0f;
    }

    private void Update()
    {
        var frame = _updates++;
        var realtime = Time.realtimeSinceStartupAsDouble;
        if (frame == 0)
        {
            RequireNear(Time.time, 0f, "paused scaled time");
            RequireNear(Time.unscaledTime, 0.125f, "capped unscaled time");
            Time.timeScale = 0.5f;
        }
        else if (frame == 1)
        {
            RequireNear(Time.time, 0.0625f, "resumed scaled time");
            RequireNear(Time.unscaledTime, 0.25f, "second capped unscaled time");
        }

        var passed = realtime >= RealtimeThreshold;
        if (passed) _kept++;
        RenderAndCheck(passed ? After : Before);
        Console.WriteLine(FormattableString.Invariant(
            $"[fixed-replay] F{frame} realtime={realtime:R} time={Time.time:R} unscaled={Time.unscaledTime:R} keep={passed} readback=1"));

        if (_delayed && frame == DelayedFrame)
        {
            const int delayMilliseconds = 4000;
            var started = System.Diagnostics.Stopwatch.GetTimestamp();
            Thread.Sleep(delayMilliseconds);
            var elapsed = System.Diagnostics.Stopwatch.GetElapsedTime(started).TotalMilliseconds;
            Console.WriteLine(FormattableString.Invariant(
                $"[fixed-replay] wall-delay requested-ms={delayMilliseconds} elapsed-ms={elapsed:F0}"));
            if (elapsed < delayMilliseconds)
                throw new InvalidOperationException($"Wall delay lasted only {elapsed:F0} ms");
        }
        if (frame == FrameCount - 1)
        {
            Console.WriteLine($"[fixed-replay] summary kept={_kept} frames={FrameCount}");
            if (_expectFixed && _kept == 0)
                throw new InvalidOperationException("Fixed replay did not reach its realtime threshold");
        }

    }

    private void RenderAndCheck(Color color)
    {
        Pixels[0] = color;
        _source.SetPixels(Pixels);
        _source.Apply();
        Graphics.Blit(_source, _target);
        var previous = RenderTexture.active;
        try
        {
            RenderTexture.active = _target;
            _readback.ReadPixels(new Rect(0, 0, 1, 1), 0, 0);
        }
        finally
        {
            RenderTexture.active = previous;
        }
        var actual = _readback.GetPixel(0, 0);
        if (actual.r != color.r || actual.g != color.g || actual.b != color.b || actual.a != color.a)
            throw new InvalidOperationException($"Synthetic draw readback was {actual}, expected {color}");
    }

    private static void RequireNear(float actual, float expected, string label)
    {
        if (Math.Abs(actual - expected) > 0.00001f)
            throw new InvalidOperationException($"{label} was {actual:R}, expected {expected:R}");
    }
}
