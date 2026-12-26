using Disunity.Native;
using UnityEngine;

namespace Disunity.Hosting;

/// <summary>Compares changed rectangles at both canvas flush points.</summary>
internal static class RectDimensionMessages
{
    private const string Message = "OnRectTransformDimensionsChange";
#if DEBUG
    [ThreadStatic] internal static Action? OnListenerVisit;
#endif

    private sealed class Listener(MonoBehaviour script, long order)
    {
        internal readonly MonoBehaviour Script = script;
        internal readonly long Order = order;
        internal Vector2? Delivered;
        internal Vector2? Snapshot;
    }

    private static readonly Dictionary<ulong, List<Listener>> ByOwner = new();
    private static DisunityRectSizeChange[] _changes = [];
    private static readonly HashSet<Listener> Pending = new();
    private static RectNotificationEpoch _observed;
    private static long _order;
    private static bool _flushing;

    internal static bool HasPendingChange => Pending.Count != 0 ||
        ByOwner.Count != 0 && _observed != PresentationReadCache.RectNotifications;

    internal static void Register(MonoBehaviour script)
    {
        if (!ScriptMessages.Defines(script.GetType(), Message)) return;
        var handle = script.gameObject.NativeHandle;
        if (!ByOwner.TryGetValue(handle, out var listeners))
        {
            Watch(handle, true);
            ByOwner.Add(handle, listeners = new());
        }
        var listener = new Listener(script, _order++);
        listeners.Add(listener);
        Pending.Add(listener);
    }

    internal static void Forget(MonoBehaviour script)
    {
        var handle = script.gameObject.RawHandle;
        if (!ByOwner.TryGetValue(handle, out var listeners)) return;
        var index = listeners.FindIndex(listener => ReferenceEquals(listener.Script, script));
        if (index < 0) return;
        Pending.Remove(listeners[index]);
        listeners.RemoveAt(index);
        if (listeners.Count != 0) return;
        ByOwner.Remove(handle);
        Watch(handle, false);
    }

    private static void Watch(ulong handle, bool watch) => DisunityHost.ThrowIfError(
        NativeBindings.disunity_ui_watch_rect_size(DisunityHost.WorldHandle, handle, watch ? 1u : 0u));

    internal static void MarkOwner(GameObject owner)
    {
        if (ByOwner.TryGetValue(owner.RawHandle, out var listeners)) Pending.UnionWith(listeners);
    }

    internal static void Reset()
    {
        ByOwner.Clear();
        _changes = [];
        Pending.Clear();
        _observed = default;
        _order = 0;
        _flushing = false;
    }

    internal static void Flush()
    {
        if (_flushing || ByOwner.Count == 0) return;
        if (RectFlushStats.Observe is not { } report)
        {
            Flush(default(NoRectFlushStats));
            return;
        }
        var counts = new int[(int)RectFlushWork.Count];
        Flush(new RectFlushStats(counts));
        report(counts);
    }

    private static void Flush<T>(T stats) where T : struct, IRectFlushStats
    {
        _flushing = true;
        try
        {
            _observed = PresentationReadCache.RectNotifications;
            CollectDirtyListeners(stats);
            stats.Add(RectFlushWork.Queued, Pending.Count);
            if (Pending.Count == 0) return;
            var batch = Pending.ToArray();
            Pending.Clear();
            Array.Sort(batch, (first, second) => first.Order.CompareTo(second.Order));
            var live = false;
            foreach (var listener in batch)
            {
                if (Deliver(listener, stats, live) && !live)
                    live = _observed != PresentationReadCache.RectNotifications;
            }
        }
        finally { _flushing = false; }
    }

    private static unsafe void CollectDirtyListeners<T>(T stats) where T : struct, IRectFlushStats
    {
        var world = DisunityHost.WorldHandle;
        var (width, height) = (DisunityHost.ViewportWidth, DisunityHost.ViewportHeight);
        uint count;
        DisunityHost.ThrowIfError(NativeBindings.disunity_ui_take_rect_size_changes(world, width, height, null, 0, &count));
        if (count == 0) return;
        if (_changes.Length < count) Array.Resize(ref _changes, Math.Max(checked((int)count), _changes.Length * 2));
        fixed (DisunityRectSizeChange* output = _changes)
            DisunityHost.ThrowIfError(NativeBindings.disunity_ui_take_rect_size_changes(world, width, height, output, count, &count));
        foreach (var change in _changes.AsSpan(0, (int)count))
        {
            stats.Add(RectFlushWork.OwnerProbe);
            if (!ByOwner.TryGetValue(change.owner, out var listeners)) continue;
            foreach (var listener in listeners)
            {
                listener.Snapshot = new(change.width, change.height);
                Pending.Add(listener);
            }
        }
    }

    private static bool Deliver<T>(Listener listener, T stats, bool live) where T : struct, IRectFlushStats
    {
#if DEBUG
        OnListenerVisit?.Invoke();
#endif
        stats.Add(RectFlushWork.Visit);
        var snapshot = listener.Snapshot;
        listener.Snapshot = null;
        var script = listener.Script;
        if (script.Life != ComponentLife.Alive || script.Destroyed || script.transform is not RectTransform rect) return false;
        if (!script.isActiveAndEnabled || !HasEnabledCanvas(script.gameObject)) return false;
        PresentationReadInstrumentation.Record(PresentationReadKind.RectListenerSize);
        stats.Add(RectFlushWork.SizeRead);
        var size = !live && snapshot is { } sampled ? sampled : rect.ReadRect(stats).size;
        if (listener.Delivered == size) return false;
        listener.Delivered = size;
        // An earlier callback can write a size this listener sees before a later callback
        // restores the native baseline. Recheck that listener even if the next take is empty.
        if (live && snapshot != size) Pending.Add(listener);
        stats.Add(RectFlushWork.Callback);
        ScriptMessages.Invoke(script, Message);
        return true;
    }

    private static bool HasEnabledCanvas(GameObject owner) =>
        ComponentQueries.Ancestors(owner).Any(candidate => candidate.GetComponent<Canvas>()?.enabled == true);
}
