using Disunity.Hosting;

namespace UnityEngine;

/// <summary>Searches components in attachment order, with the transform first.</summary>
internal static class ComponentQueries
{
    public static Component? First(GameObject owner, Type type)
    {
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
        var count = Count(owner, type);
        var results = new T[count];
        Copy(owner, type, results);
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

    private static int Count(GameObject owner, Type type)
    {
        var count = type.IsInstanceOfType(owner.transform) ? 1 : 0;
        var scripts = DisunityHost.ScriptsOf(owner);
        var native = DisunityHost.ComponentsOf(owner);
        for (var i = 0; i < scripts.Count; i++)
        {
            var value = scripts[i];
            if (value.Life < ComponentLife.Hidden && type.IsInstanceOfType(value) && !ReferenceEquals(value, owner.transform)) count++;
        }
        for (var i = 0; i < native.Count; i++)
        {
            var value = native[i];
            if (value.Life >= ComponentLife.Hidden || !type.IsInstanceOfType(value) || ReferenceEquals(value, owner.transform)) continue;
            var duplicate = false;
            for (var script = 0; script < scripts.Count; script++) duplicate |= ReferenceEquals(value, scripts[script]);
            if (!duplicate) count++;
        }
        return count;
    }

    private static void Copy<T>(GameObject owner, Type type, T[] results)
    {
        var count = 0;
        var scripts = DisunityHost.ScriptsOf(owner);
        var native = DisunityHost.ComponentsOf(owner);
        AddUnique(owner.transform, type, results, ref count);
        for (var i = 0; i < scripts.Count; i++)
            if (scripts[i].Life < ComponentLife.Hidden) AddUnique(scripts[i], type, results, ref count);
        for (var i = 0; i < native.Count; i++)
            if (native[i].Life < ComponentLife.Hidden) AddUnique(native[i], type, results, ref count);
    }

    private static void Add<T>(Component value, Type type, List<T> results)
    {
        if (value.Life < ComponentLife.Hidden && type.IsInstanceOfType(value) && !Contains(results, value)) results.Add((T)(object)value);
    }

    private static void AddUnique<T>(Component value, Type type, T[] results, ref int count)
    {
        if (!type.IsInstanceOfType(value)) return;
        for (var i = 0; i < count; i++)
            if (ReferenceEquals(results[i], value)) return;
        results[count++] = (T)(object)value;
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

    public static IEnumerable<Component> InChildren(GameObject root, Type type, bool includeInactive) =>
        (includeInactive ? Descendants(root) : ActiveDescendants(root)).SelectMany(value => On(value, type));

    public static IEnumerable<Component> InParents(GameObject start, Type type, bool includeInactive) =>
        (includeInactive ? Ancestors(start) : ActiveAncestors(start)).SelectMany(value => On(value, type));

    private static IEnumerable<GameObject> ActiveDescendants(GameObject root)
    {
        if (!root.activeSelf) yield break;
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

    private static IEnumerable<GameObject> ActiveAncestors(GameObject start)
    {
        var chain = Ancestors(start).ToList();
        var firstActive = chain.FindLastIndex(value => !value.activeSelf) + 1;
        return chain.Skip(firstActive);
    }
}
