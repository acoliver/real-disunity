namespace Disunity.Hosting;

/// <summary>Opt-in wall timing hooks for explicit camera renders and nested render phases.</summary>
internal static class RenderTiming
{
    [field: ThreadStatic]
    internal static bool Enabled { get; set; }

    internal static Span Camera()
    {
        if (!Enabled) return default;
        UpdateTiming.CameraStart();
        return new Span(camera: true, UpdateTiming.Measure("camera_render"));
    }

    internal static Span Phase(string name) =>
        Enabled ? new Span(camera: false, UpdateTiming.Measure(name)) : default;

    internal readonly struct Span : IDisposable
    {
        private readonly bool _camera;
        private readonly UpdateTiming.Scope _timing;

        internal Span(bool camera, UpdateTiming.Scope timing)
        {
            _camera = camera;
            _timing = timing;
        }

        public void Dispose()
        {
            _timing.Dispose();
            if (_camera) UpdateTiming.CameraEnd();
        }
    }
}
