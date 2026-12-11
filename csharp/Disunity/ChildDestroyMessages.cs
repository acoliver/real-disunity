using UnityEngine;

namespace Disunity.Hosting;

/// <summary>
/// Tells a parent that a child left it because the child was destroyed, as <see cref="HierarchyMessages"/> does for a
/// child moved away: the parent's scripts that define OnTransformChildrenChanged hear it once, when the child leaves.
/// DestroyImmediate removes the child at once, so its parent hears before the call returns. Destroy leaves the child
/// in place until the frame's cleanup retires it, so the parent it had when Destroy was called is remembered and told
/// then. Only the object Destroy names is remembered: its descendants leave with it, and the parent of a destroyed
/// object is not told (it is gone too). A parent destroyed in the same frame hears nothing. Destroy with a delay is
/// retired by the native world at a later frame and is not announced yet.
/// </summary>
internal static class ChildDestroyMessages
{
    private static readonly Dictionary<GameObject, GameObject?> Requested = new(ReferenceEqualityComparer.Instance);

    /// <summary>Remembers <paramref name="target"/>'s parent when a deferred Destroy is first asked for it.</summary>
    internal static void Destroying(GameObject target) =>
        Requested.TryAdd(target, target.transform.parent?.gameObject);

    /// <summary>Tells <paramref name="parent"/> that <paramref name="target"/>, destroyed at once, left it. A deferred
    /// Destroy of the same object earlier in the frame is not announced again.</summary>
    internal static void DestroyedNow(GameObject target, GameObject? parent)
    {
        Requested.Remove(target);
        Tell(parent);
    }

    /// <summary>After the frame's cleanup, tells each remembered parent that its destroyed child left.</summary>
    internal static void Retired()
    {
        if (Requested.Count == 0) return;
        foreach (var (child, parent) in Requested.ToArray())
        {
            if (!child.IsDestroyed) continue;
            Requested.Remove(child);
            Tell(parent);
        }
    }

    internal static void Reset() => Requested.Clear();

    private static void Tell(GameObject? parent)
    {
        if (parent is not null && !parent.IsDestroyed) HierarchyMessages.Children(parent);
    }
}
