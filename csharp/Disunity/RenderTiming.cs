using System.Diagnostics;

namespace Disunity.Hosting;

/// <summary>Opt-in wall timings for the work inside one explicit camera render.</summary>
internal static class RenderTiming
{
    internal static bool Enabled { get; set; }
    [ThreadStatic] private static int _depth;
    [ThreadStatic] private static int _ordinal;
    [ThreadStatic] private static int _frame;

    internal static Span Camera()
    {
        if (!Enabled) return default;
        var frame = UnityEngine.Time.frameCount;
        if (_frame != frame)
        {
            _frame = frame;
            _ordinal = 0;
        }
        _depth++;
        _ordinal++;
        return new Span("camera_render", camera: true);
    }

    internal static Span Phase(string name) => _depth == 0 ? default : new Span(name, camera: false);

    internal readonly struct Span : IDisposable
    {
        private readonly string? _name;
        private readonly bool _camera;
        private readonly long _started;

        internal Span(string name, bool camera)
        {
            _name = name;
            _camera = camera;
            _started = Stopwatch.GetTimestamp();
        }

        public void Dispose()
        {
            if (_name is null) return;
            var elapsed = Stopwatch.GetTimestamp() - _started;
            if (_camera) _depth--;
            Console.Error.WriteLine($"[managed-phase] update={_frame} camera={_ordinal} {_name} ticks={elapsed} frequency={Stopwatch.Frequency}");
        }
    }
}
