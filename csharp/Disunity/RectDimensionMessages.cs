using UnityEngine;

namespace Disunity.Hosting;

/// <summary>Compares sizes of listeners in dirty subtrees at both canvas flush points.
/// A viewport change affects all listeners. Writes during delivery remain pending for the next flush.</summary>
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
    }

    private static readonly Dictionary<GameObject, List<Listener>> ByOwner = new(ReferenceEqualityComparer.Instance);
    private static readonly HashSet<GameObject> DirtyRoots = new(ReferenceEqualityComparer.Instance);
    private static readonly HashSet<Listener> Pending = new();
    private static long _order;
    private static bool _viewportChanged;
    private static bool _flushing;

    internal static bool HasPendingChange => _viewportChanged || DirtyRoots.Count != 0 || Pending.Count != 0;

    internal static void Register(MonoBehaviour script)
    {
        if (!ScriptMessages.Defines(script.GetType(), Message)) return;
        if (!ByOwner.TryGetValue(script.gameObject, out var listeners))
            ByOwner.Add(script.gameObject, listeners = new());
        var listener = new Listener(script, _order++);
        listeners.Add(listener);
        Pending.Add(listener);
    }

    internal static void Forget(MonoBehaviour script)
    {
        if (!ByOwner.TryGetValue(script.gameObject, out var listeners)) return;
        var index = listeners.FindIndex(listener => ReferenceEquals(listener.Script, script));
        if (index >= 0)
        {
            Pending.Remove(listeners[index]);
            listeners.RemoveAt(index);
        }
        if (listeners.Count == 0) ByOwner.Remove(script.gameObject);
    }

    internal static void MarkListener(MonoBehaviour script)
    {
        if (!ByOwner.TryGetValue(script.gameObject, out var listeners)) return;
        foreach (var listener in listeners)
            if (ReferenceEquals(listener.Script, script)) { Pending.Add(listener); return; }
    }

    internal static void MarkOwner(GameObject owner)
    {
        if (ByOwner.TryGetValue(owner, out var listeners)) Pending.UnionWith(listeners);
    }

    internal static void MarkSubtree(GameObject root)
    {
        if (ByOwner.Count != 0 && !_viewportChanged) DirtyRoots.Add(root);
    }

    internal static void MarkViewport() => _viewportChanged = ByOwner.Count != 0;

    internal static void Reset()
    {
        ByOwner.Clear();
        DirtyRoots.Clear();
        Pending.Clear();
        _order = 0;
        _viewportChanged = false;
        _flushing = false;
    }

    internal static void Flush()
    {
        if (!HasPendingChange || _flushing) return;
        _flushing = true;
        try
        {
            CollectDirtyListeners();
            var batch = Pending.ToArray();
            Pending.Clear();
            Array.Sort(batch, (first, second) => first.Order.CompareTo(second.Order));
            foreach (var listener in batch) Deliver(listener);
        }
        finally { _flushing = false; }
    }

    private static void CollectDirtyListeners()
    {
        if (_viewportChanged)
        {
            foreach (var listeners in ByOwner.Values) Pending.UnionWith(listeners);
        }
        else if (DirtyRoots.Count != 0 && ByOwner.Count != 0)
        {
            var pending = new Stack<GameObject>(DirtyRoots);
            var visited = new HashSet<GameObject>(ReferenceEqualityComparer.Instance);
            while (pending.TryPop(out var owner))
            {
                if (!visited.Add(owner) || owner.IsDestroyed) continue;
                if (ByOwner.TryGetValue(owner, out var listeners)) Pending.UnionWith(listeners);
                foreach (var child in DisunityHost.UnorderedChildren(owner)) pending.Push(child);
            }
        }
        DirtyRoots.Clear();
        _viewportChanged = false;
    }

    private static void Deliver(Listener listener)
    {
#if DEBUG
        OnListenerVisit?.Invoke();
#endif
        var script = listener.Script;
        if (script.Life != ComponentLife.Alive || script.Destroyed || script.transform is not RectTransform rect
            || !script.isActiveAndEnabled) return;
        var size = rect.rect.size;
        if (listener.Delivered == size) return;
        listener.Delivered = size;
        ScriptMessages.Invoke(script, Message);
    }
}
