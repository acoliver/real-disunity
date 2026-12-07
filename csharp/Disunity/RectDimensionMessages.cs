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
        internal RectTransform? Rect;
        internal (PresentationStamp Stamp, ulong Viewport) Inputs;
        internal Vector2? Delivered;
    }

    private sealed class ListenerOwner
    {
        internal readonly List<Listener> List = new();
        internal RectListenerRevisions? Revisions;
        internal RectTransform? Rect;
        internal ulong CameraLayout;

        internal bool Collect(GameObject owner, RectNotificationEpoch epoch, bool viewportChanged)
        {
            if (owner.IsDestroyed) return false;
            var rect = owner.transform as RectTransform;
            var revisions = PresentationReadCache.RectListener(owner);
            var camera = rect?.ExtentCameraRevision(epoch.CameraLayout) ?? 0;
            var changed = Revisions != revisions || !ReferenceEquals(Rect, rect) || CameraLayout != camera || viewportChanged;
            (Revisions, Rect, CameraLayout) = (revisions, rect, camera);
            return changed;
        }
    }

    // A flattened index of listener-bearing subtrees. Native Extent stripes already include
    // ancestor edits, so probing only these owners needs no hierarchy walk or reparent maintenance.
    private static readonly Dictionary<GameObject, ListenerOwner> ByOwner = new(ReferenceEqualityComparer.Instance);
    private static readonly HashSet<Listener> Pending = new();
    private static RectNotificationEpoch _observed;
    private static long _order;
    private static bool _flushing;

    internal static bool HasPendingChange => Pending.Count != 0 ||
        ByOwner.Count != 0 && _observed != PresentationReadCache.RectNotifications;

    internal static void Register(MonoBehaviour script)
    {
        if (!ScriptMessages.Defines(script.GetType(), Message)) return;
        if (!ByOwner.TryGetValue(script.gameObject, out var owner))
            ByOwner.Add(script.gameObject, owner = new());
        var listener = new Listener(script, _order++);
        owner.List.Add(listener);
        Pending.Add(listener);
    }

    internal static void Forget(MonoBehaviour script)
    {
        if (!ByOwner.TryGetValue(script.gameObject, out var owner)) return;
        var index = owner.List.FindIndex(listener => ReferenceEquals(listener.Script, script));
        if (index < 0) return;
        Pending.Remove(owner.List[index]);
        owner.List.RemoveAt(index);
        if (owner.List.Count == 0) ByOwner.Remove(script.gameObject);
    }

    internal static void MarkOwner(GameObject owner)
    {
        if (ByOwner.TryGetValue(owner, out var listeners)) Pending.UnionWith(listeners.List);
    }

    internal static void Reset()
    {
        ByOwner.Clear();
        Pending.Clear();
        _observed = default;
        _order = 0;
        _flushing = false;
    }

    internal static void Flush()
    {
        if (_flushing || ByOwner.Count == 0) return;
        _flushing = true;
        try
        {
            CollectDirtyListeners();
            if (Pending.Count == 0) return;
            var batch = Pending.ToArray();
            Pending.Clear();
            Array.Sort(batch, (first, second) => first.Order.CompareTo(second.Order));
            foreach (var listener in batch) Deliver(listener);
        }
        finally { _flushing = false; }
    }

    private static void CollectDirtyListeners()
    {
        var epoch = PresentationReadCache.RectNotifications;
        if (epoch == _observed) return;
        var viewportChanged = epoch.Viewport != _observed.Viewport;
        _observed = epoch; // Callback writes after this snapshot are visible to the next flush.
        foreach (var (owner, listeners) in ByOwner)
            if (listeners.Collect(owner, epoch, viewportChanged)) Pending.UnionWith(listeners.List);
    }

    private static void Deliver(Listener listener)
    {
#if DEBUG
        OnListenerVisit?.Invoke();
#endif
        var script = listener.Script;
        if (script.Life != ComponentLife.Alive || script.Destroyed || script.transform is not RectTransform rect) return;
        if (ReferenceEquals(listener.Rect, rect) && listener.Inputs == rect.ExtentInputs) return;
        if (!script.isActiveAndEnabled) return;
        PresentationReadInstrumentation.Record(PresentationReadKind.RectListenerSize);
        var size = rect.rect.size;
        (listener.Rect, listener.Inputs) = (rect, rect.ExtentInputs);
        if (listener.Delivered == size) return;
        listener.Delivered = size;
        ScriptMessages.Invoke(script, Message);
    }
}
