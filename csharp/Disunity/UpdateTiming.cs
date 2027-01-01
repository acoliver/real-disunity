using System.Diagnostics;
using System.Text.Json;

namespace Disunity.Hosting;

/// <summary>Buffered, opt-in wall attribution for one managed update.</summary>
internal static class UpdateTiming
{
    private sealed class Total { internal long Ticks; internal long Inclusive; internal long Calls; internal long Value; }
    private readonly record struct Active(string Name, long ChildTicks);
    private static readonly Dictionary<string, Total> Totals = new(StringComparer.Ordinal);
    private static readonly Stack<Active> Stack = new();
    private static long _start;
    private static long _firstCamera;
    private static long _lastCamera;
    private static long _gaps;
    private static long _firstRead;
    private static int _depth;
    private static long _allocated;
    private static long _gcPause;
    private static long _frame;
    private static int _cameraCount;

    [field: ThreadStatic]
    internal static bool Enabled { get; private set; }

    internal static void Begin(ulong frame)
    {
        Totals.Clear();
        Stack.Clear();
        Enabled = true;
        _frame = unchecked((long)frame);
        _cameraCount = 0;
        _firstCamera = _lastCamera = _gaps = _firstRead = _depth = 0;
        _start = Stopwatch.GetTimestamp();
        _allocated = GC.GetTotalAllocatedBytes(false);
        _gcPause = GC.GetTotalPauseDuration().Ticks;
    }

    internal static void End()
    {
        if (!Enabled) return;
        var stop = Stopwatch.GetTimestamp();
        var allocated = GC.GetTotalAllocatedBytes(false) - _allocated;
        var pause = GC.GetTotalPauseDuration().Ticks - _gcPause;
        AddNativeTextureHoldings();
        Enabled = false;
        WriteBins(stop);
        foreach (var pair in Totals.OrderBy(pair => pair.Key, StringComparer.Ordinal))
            Console.Error.WriteLine(JsonSerializer.Serialize(new { type = "managed_attribution", frame = _frame, name = pair.Key,
                ticks = pair.Value.Ticks, inclusive = pair.Value.Inclusive, calls = pair.Value.Calls, value = pair.Value.Value, frequency = Stopwatch.Frequency }));
        Console.Error.WriteLine(JsonSerializer.Serialize(new { type = "managed_attribution", frame = _frame,
            name = "managed_allocated_bytes", value = allocated }));
        Console.Error.WriteLine(JsonSerializer.Serialize(new { type = "managed_attribution", frame = _frame,
            name = "clr_gc_pause_ticks", value = pause, frequency = TimeSpan.TicksPerSecond }));
    }

    internal static Scope Measure(string name) => Enabled ? new Scope(name) : default;

    /// <summary>A scope for one script message. <paramref name="type"/> is the script's type, or null for host work.</summary>
    internal static Scope Dispatch(Type? type, uint message) => Enabled ? new Scope(DispatchName(type, message)) : default;

    internal static Scope Api(string family) => Enabled ? new Scope(ApiName(family)) : default;

    private static void AddNativeTextureHoldings()
    {
        foreach (var holding in UnityEngine.NativeTextureHoldings.Snapshot())
        {
            Totals[holding.Key] = new Total { Calls = holding.Value.Count, Value = holding.Value.Bytes };
        }
    }

    // A profiled update opens thousands of scopes; their names are built once per family or (type, message) so
    // naming a scope allocates nothing inside the time it measures.
    private static readonly Dictionary<string, string> ApiNames = new(StringComparer.Ordinal);
    // Keyed by the type object, so a lookup hashes a reference instead of the type's name.
    private static readonly Dictionary<(Type? Type, uint Message), string> DispatchNames = new();

    private static string ApiName(string family)
    {
        if (!ApiNames.TryGetValue(family, out var name)) ApiNames.Add(family, name = "api|" + family);
        return name;
    }

    private static string DispatchName(Type? type, uint message)
    {
        if (!DispatchNames.TryGetValue((type, message), out var name))
            DispatchNames.Add((type, message), name = $"dispatch|{type?.Name ?? "host"}|{MessageName(message)}");
        return name;
    }

    internal static void CameraStart()
    {
        if (!Enabled || _depth++ != 0) return;
        var now = Stopwatch.GetTimestamp();
        if (_cameraCount++ == 0) _firstCamera = now;
        else _gaps += now - _lastCamera;
    }

    internal static void CameraEnd()
    {
        if (Enabled && --_depth == 0) _lastCamera = Stopwatch.GetTimestamp();
    }

    internal static void ReadPixelsBoundary()
    {
        if (Enabled && _firstRead == 0) _firstRead = Stopwatch.GetTimestamp();
    }

    private static void WriteBins(long stop)
    {
        var after = _lastCamera == 0 ? stop : _lastCamera;
        var split = _firstRead == 0 ? stop : Math.Max(after, _firstRead);
        Console.Error.WriteLine(JsonSerializer.Serialize(new { type = "managed_camera_bins", frame = _frame,
            cameras = _cameraCount, before = (_firstCamera == 0 ? stop : _firstCamera) - _start,
            between = _gaps, after_before_read = split - after, after_read = stop - split,
            first_read = _firstRead == 0 ? -1 : _firstRead - _start, frequency = Stopwatch.Frequency }));
    }

    internal static void Count(string name, long count)
    {
        if (Enabled) AddValue(name, count);
    }

    internal static void RequestedTexels(long count)
    {
        if (Enabled) AddValue("requested_texels", count);
    }

    internal static void CopiedBytes(long count)
    {
        if (Enabled) AddValue("copied_bytes", count);
    }

    internal static void UploadedBytes(long count)
    {
        if (Enabled) AddValue("uploaded_bytes", count);
    }

    private static void AddValue(string name, long value)
    {
        if (!Totals.TryGetValue(name, out var total)) Totals.Add(name, total = new Total());
        total.Value += value;
        total.Calls++;
    }


    private static string MessageName(uint message) => message switch
    {
        0 => "Awake", 1 => "OnEnable", 2 => "Start", 3 => "FixedUpdate", 4 => "Update", 5 => "LateUpdate",
        6 => "OnDisable", 7 => "OnDestroy", 8 => "Coroutine", 9 => "Contact", _ => "DelayedOrAsset",
    };

    private static void Add(string name, long ticks, long inclusive)
    {
        if (!Totals.TryGetValue(name, out var total)) Totals.Add(name, total = new Total());
        total.Ticks += ticks;
        total.Inclusive += inclusive;
        total.Calls++;
    }

    internal readonly struct Scope : IDisposable
    {
        private readonly string? _name;
        private readonly long _started;

        internal Scope(string name)
        {
            _name = name;
            _started = Stopwatch.GetTimestamp();
            Stack.Push(new Active(name, 0));
        }

        public void Dispose()
        {
            if (_name is null) return;
            var elapsed = Stopwatch.GetTimestamp() - _started;
            var active = Stack.Pop();
            Add(active.Name, elapsed - active.ChildTicks, elapsed);
            if (Stack.Count == 0) return;
            var parent = Stack.Pop();
            Stack.Push(parent with { ChildTicks = parent.ChildTicks + elapsed });
        }
    }
}
