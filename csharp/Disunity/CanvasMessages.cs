using UnityEngine;

namespace Disunity.Hosting;

/// <summary>
/// Sends OnCanvasGroupChanged and OnCanvasHierarchyChanged to the scripts that define them. Old World's UI
/// overrides both: a clip mask enables or disables itself by visibility on the group message and a raycast
/// target registers itself on the hierarchy message, so a panel keeps drawing through a mask or keeps its
/// stale hit list when the messages never arrive.
/// OnCanvasGroupChanged goes to the scripts on a CanvasGroup's GameObject and on every descendant when the
/// group's effective state changes: a setting written to a different value, the component enabled, disabled,
/// added or destroyed, or an object moving so that the set of enabled groups above it changes.
/// OnCanvasHierarchyChanged goes to the scripts on an object and its descendants when the nearest enabled
/// Canvas above it, the object itself included, changes: reparenting into or out of a different canvas, or a
/// Canvas being added, destroyed, enabled or disabled on the object or an ancestor.
/// Both follow the <see cref="HierarchyMessages"/> rules: only enabled scripts on active objects are told,
/// and a handler's exception is reported against its script and the remaining scripts are still told.
/// </summary>
internal static class CanvasMessages
{
    private const string GroupChanged = "OnCanvasGroupChanged";
    private const string HierarchyChanged = "OnCanvasHierarchyChanged";

    // Whether a script whose type defines either message has joined this world. Until one has, nothing can hear the
    // messages, so a reparent skips the ancestor walk it would need to decide whether to send them.
    private static bool _heard;

    /// <summary>Notes a script joining the world; one that defines either message turns the reparent checks on.</summary>
    internal static void Register(MonoBehaviour script) =>
        _heard |= ScriptMessages.Defines(script.GetType(), GroupChanged)
            || ScriptMessages.Defines(script.GetType(), HierarchyChanged);

    internal static void Reset() => _heard = false;

    /// <summary>Tells <paramref name="group"/>'s object and every descendant that the group's state changed.
    /// A handler can reparent or destroy the subtree, so it is listed before anything runs.</summary>
    internal static void Group(CanvasGroup? group)
    {
        if (!_heard || group is null || group.Destroyed) return;
        foreach (var target in Subtree(group.gameObject).ToArray()) Send(target, GroupChanged);
    }

    /// <summary>Tells <paramref name="changed"/> and every descendant that the nearest enabled canvas above
    /// them changed. The subtree is listed before anything runs, as for <see cref="Group"/>.</summary>
    internal static void Hierarchy(GameObject? changed)
    {
        if (!_heard || changed is null || changed.IsDestroyed) return;
        foreach (var target in Subtree(changed).ToArray()) Send(target, HierarchyChanged);
    }

    /// <summary>After <paramref name="moved"/> changed parent, tells its subtree once: the canvas hierarchy
    /// message when the nearest enabled canvas above it changed, else the group message when the set of
    /// enabled groups above it changed. Either parent may be null (the scene root), and nothing is sent when
    /// neither changed. This runs after <see cref="HierarchyMessages.Moved"/>, so a script that both moves
    /// and hears the transform messages keeps them exactly as before.</summary>
    internal static void Moved(GameObject moved, GameObject? from, GameObject? to)
    {
        if (!_heard || moved.IsDestroyed || ReferenceEquals(from, to)) return;
        if (!ReferenceEquals(NearestCanvas(from), NearestCanvas(to))) Hierarchy(moved);
        else if (!GroupsAbove(from).SetEquals(GroupsAbove(to))) foreach (var target in Subtree(moved).ToArray()) Send(target, GroupChanged);
    }

    // The nearest enabled canvas a child of <paramref name="parent"/> draws through (the parent itself included),
    // or null at the scene root: a move into or out of that canvas changes what the moved object draws through,
    // while a move within one canvas changes nothing for it.
    private static Canvas? NearestCanvas(GameObject? parent) => Chain(parent)
        .Select(owner => owner.GetComponent<Canvas>()).FirstOrDefault(canvas => canvas?.enabled == true);

    // The enabled groups a child of <paramref name="parent"/> sits under, the parent's own groups included.
    private static HashSet<ulong> GroupsAbove(GameObject? parent) => Chain(parent)
        .SelectMany(owner => owner.GetComponents<CanvasGroup>()).Where(group => group.enabled)
        .Select(group => group.Handle).ToHashSet();

    // The parent and every ancestor of it, nearest first; empty at the scene root.
    private static IEnumerable<GameObject> Chain(GameObject? parent) =>
        parent is null ? [] : ComponentQueries.Ancestors(parent).Where(owner => !owner.IsDestroyed);

    private static IEnumerable<GameObject> Subtree(GameObject top)
    {
        var pending = new Stack<GameObject>();
        pending.Push(top);
        while (pending.Count > 0)
        {
            var next = pending.Pop();
            if (next.IsDestroyed) continue;
            yield return next;
            var transform = next.transform;
            for (var i = transform.childCount - 1; i >= 0; i--) pending.Push(transform.GetChild(i).gameObject);
        }
    }

    private static void Send(GameObject target, string message)
    {
        // A handler can move or deactivate the subtree, so each object is rechecked before it is told.
        if (target.IsDestroyed || !target.activeInHierarchy) return;
        foreach (var script in target.GetComponents<MonoBehaviour>())
        {
            if (script.Life != ComponentLife.Alive || script.Destroyed || !script.enabled) continue;
            if (!ScriptMessages.Defines(script.GetType(), message)) continue;
            ScriptMessages.Invoke(script, message);
        }
    }
}
