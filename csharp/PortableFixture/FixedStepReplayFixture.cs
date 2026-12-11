using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

namespace PortableFixture;

public sealed class FixedStepReplayFixture : MonoBehaviour
{
    private const double RealtimeThreshold = 1.5;
    private const int DelayedFrame = 2;
    private const int FrameCount = 24;
    private const int TargetSize = 32;
    private static readonly Color32 DrawColor = new(255, 0, 255, 255);
    private static readonly Color32 Poison = new(3, 5, 7, 255);
    private static readonly Color32[] PoisonPixels = Enumerable.Repeat(Poison, TargetSize * TargetSize).ToArray();

    private Camera _camera = null!;
    private Color32[] _actualPixels = null!;
    private Texture2D _readback = null!;
    private RenderTexture _target = null!;
    private int _updates;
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

        var texture = new Texture2D(8, 8, TextureFormat.RGBA32, false);
        var pixels = Enumerable.Repeat(DrawColor, 64).ToArray();
        texture.SetPixels32(pixels);
        texture.Apply();
        var sprite = Sprite.Create(texture, new Rect(0, 0, 8, 8), new Vector2(0.5f, 0.5f), 8);
        var spriteObject = DisunityHost.CreateGameObject();
        spriteObject.transform.position = new Vector3(0, 0, 2);
        spriteObject.AddComponent<SpriteRenderer>().sprite = sprite;

        fixture._camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        fixture._camera.orthographic = true;
        fixture._camera.orthographicSize = 1;
        fixture._camera.aspect = 1;
        fixture._camera.nearClipPlane = 0.1f;
        fixture._camera.farClipPlane = 10;
        fixture._camera.cullingMask = 1 << spriteObject.layer;
        fixture._target = new RenderTexture(TargetSize, TargetSize, 0, UnityEngine.Experimental.Rendering.GraphicsFormat.R8G8B8A8_UNorm);
        fixture._camera.targetTexture = fixture._target;
        fixture._readback = new Texture2D(TargetSize, TargetSize, TextureFormat.RGBA32, false);
        fixture._actualPixels = new Color32[TargetSize * TargetSize];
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

        var visible = realtime >= RealtimeThreshold;
        _camera.cullingMask = visible ? 1 << gameObject.layer : 0;
        var sentinel = new Color32((byte)(32 + frame), (byte)(80 + frame), (byte)(128 + frame), 255);
        DrawAndCheck(frame, sentinel, visible);
        Console.WriteLine(FormattableString.Invariant(
            $"[fixed-replay] F{frame} realtime={realtime:R} time={Time.time:R} unscaled={Time.unscaledTime:R} visible={visible} interior={Pixel(16, 16)} control={Pixel(2, 2)}"));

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
            Console.WriteLine($"[fixed-replay] summary frames={FrameCount}");
    }

    private void DrawAndCheck(int frame, Color32 sentinel, bool visible)
    {
        var context = new ScriptableRenderContext();
        context.SetupCameraProperties(_camera);
        using var commands = new CommandBuffer { name = "Fixed-step sprite culling" };
        commands.SetRenderTarget(new RenderTargetIdentifier(BuiltinRenderTextureType.CameraTarget));
        commands.ClearRenderTarget(RTClearFlags.All, sentinel, 1, 0);
        context.ExecuteCommandBuffer(commands);
        commands.Clear();

        if (!_camera.TryGetCullingParameters(out var parameters))
            throw new InvalidOperationException("fixed replay camera culling parameters unavailable");
        var cull = context.Cull(ref parameters);
        var drawing = new DrawingSettings(new ShaderTagId("SRPDefaultUnlit"), new SortingSettings(_camera)
            { criteria = SortingCriteria.CommonTransparent });
        var list = new RendererListParams(cull, drawing, new FilteringSettings(RenderQueueRange.transparent));
        commands.DrawRendererList(context.CreateRendererList(ref list));
        context.ExecuteCommandBuffer(commands);
        context.Submit();

        var previous = RenderTexture.active;
        try
        {
            RenderTexture.active = _target;
            _readback.SetPixels32(PoisonPixels);
            _readback.Apply();
            _readback.ReadPixels(new Rect(0, 0, TargetSize, TargetSize), 0, 0);
        }
        finally
        {
            RenderTexture.active = previous;
        }

        _actualPixels = _readback.GetPixels32();
        var interior = Pixel(16, 16);
        var control = Pixel(2, 2);
        var expectedInterior = visible ? DrawColor : sentinel;
        if (!Same(PixelBytes(16, 16), expectedInterior) || !Same(PixelBytes(2, 2), sentinel))
            throw new InvalidOperationException(
                $"F{frame} draw evidence interior={interior}, control={control}, " +
                $"expected interior={expectedInterior}, control={sentinel}");
    }

    private string Pixel(int x, int y)
    {
        var pixel = PixelBytes(x, y);
        return FormattableString.Invariant($"{pixel.r},{pixel.g},{pixel.b},{pixel.a}");
    }

    private Color32 PixelBytes(int x, int y) => _actualPixels[y * TargetSize + x];

    private static bool Same(Color32 actual, Color32 expected) =>
        actual.r == expected.r && actual.g == expected.g &&
        actual.b == expected.b && actual.a == expected.a;

    private static void RequireNear(float actual, float expected, string label)
    {
        if (Math.Abs(actual - expected) > 0.00001f)
            throw new InvalidOperationException($"{label} was {actual:R}, expected {expected:R}");
    }
}
