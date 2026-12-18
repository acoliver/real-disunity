using Disunity.Hosting;

namespace UnityEngine;

/// <summary>The searches behind the GetComponent family of <see cref="GameObject"/> and <see cref="Component"/>.
/// Components come in attachment order, the transform first. A search below or above an object includes
/// inactive objects only when asked, as Unity's does. The single-object searches walk the component lists
/// directly: the game calls them hundreds of thousands of times while it loads, so they must not allocate.</summary>
internal static class ComponentQueries
{
    // Matches gathered before the result array is sized. Nothing a search calls runs game code, so one buffer per
    // thread cannot be reentered.
    [ThreadStatic] private static Component[]? _matches;

#if DEBUG
    /// <summary>How many single-component lookups ran on this thread; tests read it.</summary>
    [ThreadStatic] internal static int FirstLookups;
#endif

    public static Component? First(GameObject owner, Type type)
    {
#if DEBUG
        FirstLookups++;
#endif
        using var timing = UpdateTiming.Api("GetComponent");
        ArgumentNullException.ThrowIfNull(type);
        var scripts = DisunityHost.ScriptsOf(owner);
        var native = DisunityHost.ComponentsOf(owner);
        if (type.IsInstanceOfType(owner.transform)) return owner.transform;
        for (var i = 0; i < scripts.Count; i++)
        {
            var value = scripts[i];
            if (value.Life < ComponentLife.Hidden && type.IsInstanceOfType(value)) return value;
        }
        for (var i = 0; i < native.Count; i++)
        {
            var value = native[i];
            if (value.Life < ComponentLife.Hidden && type.IsInstanceOfType(value)) return value;
        }
        return null;
    }

    public static T[] All<T>(GameObject owner, Type type)
    {
        using var timing = UpdateTiming.Api("GetComponent");
        ArgumentNullException.ThrowIfNull(type);
        var scripts = DisunityHost.ScriptsOf(owner);
        var native = DisunityHost.ComponentsOf(owner);
        var capacity = 1 + scripts.Count + native.Count;
        var matches = _matches is { } buffer && buffer.Length >= capacity ? buffer : _matches = new Component[capacity];
        var count = 0;
        AddUnique(owner.transform, type, matches, ref count);
        for (var i = 0; i < scripts.Count; i++)
            if (scripts[i].Life < ComponentLife.Hidden) AddUnique(scripts[i], type, matches, ref count);
        for (var i = 0; i < native.Count; i++)
            if (native[i].Life < ComponentLife.Hidden) AddUnique(native[i], type, matches, ref count);
        var results = new T[count];
        for (var i = 0; i < count; i++) results[i] = (T)(object)matches[i];
        System.Array.Clear(matches, 0, count);
        return results;
    }

    public static void Fill<T>(GameObject owner, Type type, List<T> results)
    {
        using var timing = UpdateTiming.Api("GetComponent");
        ArgumentNullException.ThrowIfNull(type);
        ArgumentNullException.ThrowIfNull(results);
        results.Clear();
        var scripts = DisunityHost.ScriptsOf(owner);
        var native = DisunityHost.ComponentsOf(owner);
        if (type.IsInstanceOfType(owner.transform)) results.Add((T)(object)owner.transform);
        for (var i = 0; i < scripts.Count; i++) Add(scripts[i], type, results);
        for (var i = 0; i < native.Count; i++) Add(native[i], type, results);
    }

    public static IEnumerable<Component> On(GameObject owner, Type type)
    {
        ArgumentNullException.ThrowIfNull(type);
        var matches = All<Component>(owner, type);
        for (var i = 0; i < matches.Length; i++) yield return matches[i];
    }

    private static void Add<T>(Component value, Type type, List<T> results)
    {
        if (value.Life < ComponentLife.Hidden && type.IsInstanceOfType(value) && !Contains(results, value)) results.Add((T)(object)value);
    }

    private static void AddUnique(Component value, Type type, Component[] matches, ref int count)
    {
        if (!type.IsInstanceOfType(value)) return;
        for (var i = 0; i < count; i++)
            if (ReferenceEquals(matches[i], value)) return;
        matches[count++] = value;
    }

    public static void Fill<T>(List<T> results, IEnumerable<Component> found)
    {
        ArgumentNullException.ThrowIfNull(results);
        results.Clear();
        foreach (var value in found) results.Add((T)(object)value);
    }

    private static bool Contains<T>(List<T> results, Component value)
    {
        for (var i = 0; i < results.Count; i++)
            if (ReferenceEquals(results[i], value)) return true;
        return false;
    }

    /// <summary>The object and then its descendants, depth first in sibling order.</summary>
    public static IEnumerable<GameObject> Descendants(GameObject root)
    {
        var pending = new Stack<GameObject>();
        pending.Push(root);
        while (pending.Count > 0)
        {
            var next = pending.Pop();
            yield return next;
            var below = DisunityHost.ChildrenOf(next.RawHandle);
            for (var i = below.Count - 1; i >= 0; i--) pending.Push(below[i]);
        }
    }

    /// <summary>The object, its parent, and so on up to the root.</summary>
    public static IEnumerable<GameObject> Ancestors(GameObject start)
    {
        for (Transform? current = start.transform; current is not null; current = current.parent) yield return current.gameObject;
    }

    // A search starts at its caller whether or not the caller is active: the caller's own components and those of
    // each descendant reached through objects that are active themselves count, and an inactive descendant and its
    // subtree are skipped, whatever the objects above the caller are. An Old World run (gpujob 001513) shows the
    // game assigning menu button labels from a clone that is still inactive, and the original labels those buttons,
    // so the search on an inactive caller finds the caller's active-self descendants.
    public static IEnumerable<Component> InChildren(GameObject root, Type type, bool includeInactive) =>
        (includeInactive ? Descendants(root) : ActiveDescendants(root)).SelectMany(value => On(value, type));

    public static IEnumerable<Component> InParents(GameObject start, Type type, bool includeInactive) =>
        (includeInactive ? Ancestors(start) : ActiveAncestors(start)).SelectMany(value => On(value, type));

    /// <summary>The caller and the descendants it reaches through objects that are active themselves, depth first
    /// in sibling order, skipping each inactive descendant's subtree.</summary>
    private static IEnumerable<GameObject> ActiveDescendants(GameObject root)
    {
        var pending = new Stack<GameObject>();
        pending.Push(root);
        while (pending.Count > 0)
        {
            var next = pending.Pop();
            yield return next;
            var children = DisunityHost.ChildrenOf(next.RawHandle);
            for (var i = children.Count - 1; i >= 0; i--)
                if (children[i].activeSelf) pending.Push(children[i]);
        }
    }

    /// <summary>The ancestors a search finds: those whose own chain up to the root is active.</summary>
    private static IEnumerable<GameObject> ActiveAncestors(GameObject start)
    {
        var chain = Ancestors(start).ToList();
        var firstActive = chain.FindLastIndex(value => !value.activeSelf) + 1;
        return chain.Skip(firstActive);
    }
}
