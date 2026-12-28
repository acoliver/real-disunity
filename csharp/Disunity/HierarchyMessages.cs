using UnityEngine;

namespace Disunity.Hosting;

/// <summary>
/// Sends OnTransformChildrenChanged and transform-parent messages to scripts that define them when a script
/// changes the hierarchy. Before messages run while the old parent is in place; changed messages run after the move.
/// A UI element that lays out its children marks its layout dirty on these messages.
/// The parent the object left and the parent it joined each hear that their children changed; the moved object
/// and every object below it hear before and after parent messages. Only enabled scripts are told; child-change
/// handlers additionally require an active object. A handler's exception is reported against its
/// script and the other scripts are still told.
/// </summary>
internal static class HierarchyMessages
{
    private const string ChildrenChanged = "OnTransformChildrenChanged";
    private const string ParentChanged = "OnTransformParentChanged";
    private const string BeforeParentChanged = "OnBeforeTransformParentChanged";
    // Bound hostile reparenting handlers while still allowing ordinary nested moves to settle.
    private const int MaximumBeforePasses = 8;
    private static readonly HashSet<MonoBehaviour> BeforeInProgress = new();

    /// <summary>Notifies the listed subtree before its top object changes parent.</summary>
    internal static void BeforeMove(GameObject moved, GameObject? from, GameObject? to)
    {
        if (ReferenceEquals(from, to)) return;
        for (var pass = 0; pass < MaximumBeforePasses; pass++)
        {
            var notifiedParent = moved.transform.parent?.gameObject;
            foreach (var target in Below(moved).ToArray()) SendBefore(target);
            if (moved.IsDestroyed || ReferenceEquals(moved.transform.parent?.gameObject, notifiedParent)) return;
        }
    }

    private static void SendBefore(GameObject target)
    {
        if (target.IsDestroyed) return;
        foreach (var script in target.GetComponents<MonoBehaviour>())
        {
            if (script.Life != ComponentLife.Alive || script.Destroyed || !script.enabled
                || !ScriptMessages.Defines(script.GetType(), BeforeParentChanged) || !BeforeInProgress.Add(script)) continue;
            try { ScriptMessages.Invoke(script, BeforeParentChanged); }
            finally { BeforeInProgress.Remove(script); }
        }
    }

    /// <summary>Tells the hierarchy that <paramref name="moved"/> went from <paramref name="from"/> to its
    /// current parent. Either parent may be null (the scene root), and nothing is sent when they are the same.</summary>
    internal static void Moved(GameObject moved, GameObject? from, GameObject? to)
    {
        if (ReferenceEquals(from, to)) return;
        foreach (var target in Below(moved)) Send(target, ParentChanged);
        if (from is not null) Send(from, ChildrenChanged);
        if (to is not null) Send(to, ChildrenChanged);
    }

    /// <summary>Notifies the still-parented subtree when a requested move changes no parent.</summary>
    internal static void ParentUnchanged(GameObject moved)
    {
        foreach (var target in Below(moved)) Send(target, ParentChanged);
    }

    /// <summary>Tells <paramref name="parent"/> that a child arrived under it or left it.</summary>
    internal static void Children(GameObject? parent)
    {
        if (parent is not null) Send(parent, ChildrenChanged);
    }

    private static IEnumerable<GameObject> Below(GameObject top)
    {
        var pending = new Stack<GameObject>();
        pending.Push(top);
        while (pending.Count > 0)
        {
            var next = pending.Pop();
            yield return next;
            var transform = next.transform;
            for (var i = transform.childCount - 1; i >= 0; i--) pending.Push(transform.GetChild(i).gameObject);
        }
    }

    private static void Send(GameObject target, string message)
    {
        // A move can deactivate the subtree; its scripts still need the new ancestry during the move.
        var requiresActive = message == ChildrenChanged;
        if (target.IsDestroyed || (requiresActive && !target.activeInHierarchy)) return;
        foreach (var script in target.GetComponents<MonoBehaviour>())
        {
            if (script.Life != ComponentLife.Alive || script.Destroyed) continue;
            if (!(requiresActive ? script.isActiveAndEnabled : script.enabled)) continue;
            if (!ScriptMessages.Defines(script.GetType(), message)) continue;
            ScriptMessages.Invoke(script, message);
        }
    }
}
