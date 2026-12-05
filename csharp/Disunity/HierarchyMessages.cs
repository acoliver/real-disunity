using UnityEngine;

namespace Disunity.Hosting;

/// <summary>
/// Sends OnTransformChildrenChanged and OnTransformParentChanged to the scripts that define them when a script
/// changes the hierarchy. A UI element that lays out its children (Old World's BaseUI, for one) marks its layout
/// dirty on these messages; without them a panel keeps the size it had before its children arrived.
/// The parent the object left and the parent it joined each hear that their children changed; the moved object
/// and every object below it hear that their parent changed. Only enabled scripts on active objects are told,
/// the engine's choice, as for <see cref="RectDimensionMessages"/>. A handler's exception is reported against its
/// script and the other scripts are still told.
/// </summary>
internal static class HierarchyMessages
{
    private const string ChildrenChanged = "OnTransformChildrenChanged";
    private const string ParentChanged = "OnTransformParentChanged";

    /// <summary>Tells the hierarchy that <paramref name="moved"/> went from <paramref name="from"/> to its
    /// current parent. Either parent may be null (the scene root), and nothing is sent when they are the same.</summary>
    internal static void Moved(GameObject moved, GameObject? from, GameObject? to)
    {
        if (ReferenceEquals(from, to)) return;
        foreach (var target in Below(moved)) Send(target, ParentChanged);
        if (from is not null) Send(from, ChildrenChanged);
        if (to is not null) Send(to, ChildrenChanged);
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
